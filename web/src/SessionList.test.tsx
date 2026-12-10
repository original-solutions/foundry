import { useRef, useState } from "react";
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { pulse } from "./alerts";
import { fleet, withFactory, type MachineView } from "./fleet";
import { needing } from "./needing";
import { SessionList, useSessionsList } from "./SessionList";
import { TerminalActions } from "./TerminalMenu";
import { factoryStatus, ME, OTHER, sample, session, settings, terminal, workspace } from "./test-fixtures";
import { json, renderApp } from "./test-utils";

describe("SessionList and the factory", () => {
  it("says what a held-up run is stuck on in place of its failed session's state, under needs you, with the whole reason on hover", async () => {
    const reason = "gate red: make check fails on main, see the gate log";
    const machines = withFactory(
      fleet([sample(ME, 1), workspace(ME, "w2", "fac/1027-2"), terminal(ME, "t2", "w2"), session(ME, "s2", "w2", "t2", "failed")], settings()),
      factoryStatus("p1", {}, { "o__r__1027__2": { kind: "stuck", workspaces: ["w2"], reason } }),
    );
    await renderApp(<SessionList machines={machines} docked focus={false} onDock={vi.fn()} onPick={vi.fn()} />);
    const needs = screen.getByRole("group", { name: "Needs you" });
    const row = within(needs).getByRole("link", { name: `fac/1027-2 / opus: Failed — Stuck · ${reason}` });
    const label = within(row).getByText("Stuck · gate red: make check…");
    expect(label.getAttribute("title")).toBe(`Failed — Stuck · ${reason}`);
    expect(within(row).queryByText("Ended")).toBeNull();
  });

  it("reads one number for what needs you: needing, the tab's pulse and the Needs you group, with a held-up run that has nothing to answer left out", async () => {
    const machines = withFactory(
      fleet(
        [
          sample(ME, 1),
          workspace(ME, "w1", "fac/1-1"),
          terminal(ME, "t1", "w1"),
          session(ME, "s1", "w1", "t1", "waiting_for_you"),
          workspace(ME, "w2", "fac/2-1"),
          workspace(ME, "w3", "by hand"),
          terminal(ME, "t3", "w3"),
          session(ME, "s3", "w3", "t3", "waiting_for_you"),
        ],
        settings(),
      ),
      factoryStatus("p1", {}, { o__r__1__1: { kind: "stuck", workspaces: ["w1"] }, o__r__2__1: { kind: "needs_info", workspaces: ["w2"] } }),
    );
    expect(needing(machines)).toHaveLength(2);
    expect(pulse(machines).needYou).toBe(2);
    await renderApp(<SessionList machines={machines} docked focus={false} onDock={vi.fn()} onPick={vi.fn()} />);
    expect(within(screen.getByRole("group", { name: "Needs you" })).getAllByRole("link")).toHaveLength(2);
  });

  it("leaves a live building run's waiting terminal out of the Needs you group, as it is out of needing and the pulse", async () => {
    const machines = withFactory(
      fleet(
        [
          sample(ME, 1),
          workspace(ME, "w1", "fac/1-1"),
          terminal(ME, "t1", "w1"),
          session(ME, "s1", "w1", "t1", "waiting_for_you"),
          workspace(ME, "w3", "by hand"),
          terminal(ME, "t3", "w3"),
          session(ME, "s3", "w3", "t3", "waiting_for_you"),
        ],
        settings(),
      ),
      factoryStatus("p1", { o__r__1__1: ["w1"] }),
    );
    expect(needing(machines)).toHaveLength(1);
    expect(pulse(machines).needYou).toBe(1);
    await renderApp(<SessionList machines={machines} docked focus={false} onDock={vi.fn()} onPick={vi.fn()} />);
    expect(within(screen.getByRole("group", { name: "Needs you" })).getAllByRole("link")).toHaveLength(1);
  });

  it("reads the same 2 with a third held-up run whose only terminal needs nothing", async () => {
    const machines = withFactory(
      fleet(
        [
          sample(ME, 1),
          workspace(ME, "w1", "fac/1-1"),
          terminal(ME, "t1", "w1"),
          session(ME, "s1", "w1", "t1", "waiting_for_you"),
          workspace(ME, "w2", "fac/2-1"),
          workspace(ME, "w3", "by hand"),
          terminal(ME, "t3", "w3"),
          session(ME, "s3", "w3", "t3", "waiting_for_you"),
          workspace(ME, "w4", "fac/4-1"),
          terminal(ME, "t4", "w4"),
          session(ME, "s4", "w4", "t4", "idle"),
        ],
        settings(),
      ),
      factoryStatus("p1", {}, { o__r__1__1: { kind: "stuck", workspaces: ["w1"] }, o__r__2__1: { kind: "needs_info", workspaces: ["w2"] }, o__r__4__1: { kind: "stuck", workspaces: ["w4"] } }),
    );
    expect(needing(machines)).toHaveLength(2);
    expect(pulse(machines).needYou).toBe(2);
    await renderApp(<SessionList machines={machines} docked focus={false} onDock={vi.fn()} onPick={vi.fn()} />);
    expect(within(screen.getByRole("group", { name: "Needs you" })).getAllByRole("link")).toHaveLength(2);
  });
});

function machines() {
  const records = [
    sample(ME, 1),
    workspace(ME, "w1", "fix login"),
    terminal(ME, "t1", "w1", "running"),
    session(ME, "s1", "w1", "t1", "working", { model: "opus" }),
    terminal(ME, "t2", "w1", "running"),
    workspace(ME, "w2", "many"),
    ...Array.from({ length: 8 }, (_, i) => terminal(ME, `m${i}`, "w2", "running")),
    workspace(OTHER, "w3", "on the laptop"),
    terminal(OTHER, "t3", "w3", "running"),
    session(OTHER, "s3", "w3", "t3", "waiting_for_you", { model: "opus" }),
  ];
  return fleet(records, settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }, { id: OTHER, name: "laptop", address: "", key: "" }] }));
}

function Held({ machines, selected }: { machines: MachineView[]; selected?: string }) {
  const button = useRef<HTMLButtonElement>(null);
  const list = useSessionsList(selected, button);
  return (
    <>
      <button ref={button} type="button" aria-expanded={list.open} onClick={list.toggle}>
        Sessions
      </button>
      <main>pane</main>
      {list.open && <SessionList machines={machines} selected={selected} docked={list.docked} focus={list.asked} onDock={list.dock} onPick={list.pick} />}
    </>
  );
}

describe("SessionList", () => {
  afterEach(() => localStorage.clear());
  const button = () => screen.getByRole("button", { name: "Sessions" });
  const list = () => screen.queryByRole("region", { name: "Sessions" });
  const labels = (group: string) => within(within(list()!).getByRole("group", { name: group })).getAllByRole("link").map((l) => l.getAttribute("aria-label"));

  it("opens as one list grouped by state, most urgent first, each a link to its terminal", async () => {
    await renderApp(<Held machines={machines()} selected="t2" />);
    expect(list()).toBeNull();
    fireEvent.click(button());

    expect(button().getAttribute("aria-expanded")).toBe("true");
    expect(within(list()!).getAllByRole("group").map((g) => g.getAttribute("aria-label"))).toEqual(["Needs you", "Working", "Ready"]);
    expect(labels("Needs you")).toEqual(["on the laptop / opus: Needs you"]);
    expect(labels("Working")).toEqual(["fix login / opus: Working"]);
    expect(labels("Ready")).toHaveLength(9);
    const open = within(list()!).getByRole("link", { name: "fix login / shell: Open" });
    expect(open.getAttribute("href")).toBe("/terminals/t2");
    expect(open.getAttribute("aria-current")).toBe("true");
    expect(within(list()!).getByRole("link", { name: "on the laptop / opus: Needs you" }).textContent).toMatch(/laptop/);
  });

  it("marks the row of the terminal the page shows as the current page", async () => {
    await renderApp(<Held machines={machines()} />, "/terminals/t2");
    fireEvent.click(button());

    expect(within(list()!).getByRole("link", { name: "fix login / shell: Open" }).getAttribute("aria-current")).toBe("page");
    expect(within(list()!).getByRole("link", { name: "fix login / opus: Working" }).getAttribute("aria-current")).toBeNull();
  });

  it("opens a picked row's terminal in the page, and leaves a modified or middle click to the browser with the list open", async () => {
    const { router } = await renderApp(<Held machines={machines()} />);
    fireEvent.click(button());
    const row = () => within(list()!).getByRole("link", { name: "fix login / opus: Working" });

    expect(fireEvent.click(row(), { metaKey: true })).toBe(true);
    expect(fireEvent.click(row(), { ctrlKey: true })).toBe(true);
    expect(fireEvent.click(row(), { button: 1 })).toBe(true);
    expect(list()).not.toBeNull();
    expect(router.state.location.pathname).toBe("/");

    expect(fireEvent.click(row())).toBe(false);
    expect(list()).toBeNull();
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t1"));
  });

  it("says which project each session is for, as the board's card does", async () => {
    await renderApp(<Held machines={machines()} />);
    fireEvent.click(button());

    const row = within(list()!).getByRole("link", { name: "fix login / opus: Working" });
    expect(row.textContent).toMatch(/demo·fix login/);
  });

  it("says a live factory run's stuck session is quiet, as the board does", async () => {
    const records = [sample(ME, 1), workspace(ME, "w1", "fac 162"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "stuck")];
    const run = withFactory(fleet(records, settings()), factoryStatus("p1", { "original-solutions__foundry__162__1": ["w1"] }));
    await renderApp(<Held machines={run} />);
    fireEvent.click(button());

    expect(labels("Working")).toEqual(["fac 162 / opus: Quiet 10+ min"]);
  });

  it("names a factory run's row by its project and issue, leaving out the workspace name that repeats the issue", async () => {
    const records = [sample(ME, 1), workspace(ME, "w1", "fac 162"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "working")];
    const run = withFactory(fleet(records, settings()), factoryStatus("p1", { "original-solutions__foundry__162__1": ["w1"] }));
    await renderApp(<Held machines={run} />);
    fireEvent.click(button());

    const row = within(list()!).getByRole("link", { name: "fac 162 / opus: Working" });
    expect(row.textContent).toMatch(/demo#162/);
    expect(row.textContent).not.toMatch(/fac 162/);
  });

  it("closes when a session is picked, on Escape with the focus back on its button, or from its button", async () => {
    await renderApp(<Held machines={machines()} />);

    fireEvent.click(button());
    fireEvent.click(within(list()!).getByRole("link", { name: "fix login / opus: Working" }));
    expect(list()).toBeNull();

    fireEvent.click(button());
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
    expect(list()).toBeNull();
    expect(document.activeElement).toBe(button());

    fireEvent.click(button());
    fireEvent.click(button());
    expect(list()).toBeNull();
  });

  it("closes on a press in the main pane, and when another terminal opens", async () => {
    function Opening() {
      const [selected, open] = useState("t1");
      return (
        <>
          <button type="button" onClick={() => open("t2")}>
            Open another
          </button>
          <Held machines={machines()} selected={selected} />
        </>
      );
    }
    await renderApp(<Opening />);
    fireEvent.click(button());
    fireEvent.pointerDown(screen.getByRole("main"));
    expect(list()).toBeNull();

    fireEvent.click(button());
    expect(list()).not.toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Open another" }));
    expect(list()).toBeNull();
    expect(button().getAttribute("aria-expanded")).toBe("false");
  });

  it("docks, where a pick and Escape leave it open, and keeps it docked next time", async () => {
    const { unmount } = await renderApp(<Held machines={machines()} />);
    fireEvent.click(button());
    expect(within(list()!).queryByRole("button", { name: "Dock beside the rail" })).toBeNull();
    fireEvent.click(within(list()!).getByRole("button", { name: "Dock beside the page" }));
    expect(localStorage.getItem("foundry.sessions")).toBe("docked");

    fireEvent.click(within(list()!).getByRole("link", { name: "fix login / opus: Working" }));
    fireEvent.keyDown(document.body, { key: "Escape" });
    fireEvent.pointerDown(screen.getByRole("main"));
    expect(list()).not.toBeNull();
    unmount();

    await renderApp(<Held machines={machines()} />);
    expect(list()).not.toBeNull();
    fireEvent.click(within(list()!).getByRole("button", { name: "Undock" }));
    expect(localStorage.getItem("foundry.sessions")).toBe("flyout");
    fireEvent.click(within(list()!).getByRole("link", { name: "fix login / opus: Working" }));
    expect(list()).toBeNull();
  });

  it("leaves the focus where it is when a docked list shows by itself, and takes it when opened from its button", async () => {
    localStorage.setItem("foundry.sessions", "docked");
    await renderApp(<Held machines={machines()} selected="t2" />);

    expect(list()).not.toBeNull();
    expect(document.activeElement).toBe(document.body);

    fireEvent.click(button());
    expect(list()).toBeNull();
    fireEvent.click(button());
    expect(document.activeElement).toBe(within(list()!).getByRole("link", { name: "fix login / shell: Open" }));
  });

  it("leaves the focus where the person put it when the fleet updates after the list opened", async () => {
    function Updating() {
      const [selected, setSelected] = useState("t2");
      return (
        <>
          <button type="button" onClick={() => setSelected("t1")}>
            Update
          </button>
          <SessionList machines={machines()} selected={selected} docked={false} focus onDock={vi.fn()} onPick={vi.fn()} />
        </>
      );
    }
    await renderApp(<Updating />);
    expect(document.activeElement).toBe(screen.getByRole("link", { name: "fix login / shell: Open" }));
    const update = screen.getByRole("button", { name: "Update" });
    act(() => update.focus());
    fireEvent.click(update);
    expect(document.activeElement).toBe(update);
  });

  it("is one Tab stop, on the open terminal's row or else the first, which moves with the focus", async () => {
    localStorage.setItem("foundry.sessions", "docked");
    const { unmount } = await renderApp(<Held machines={machines()} selected="t2" />);
    const stops = () => within(list()!).getAllByRole("link").filter((l) => l.tabIndex === 0).map((l) => l.getAttribute("aria-label"));

    expect(stops()).toEqual(["fix login / shell: Open"]);
    fireEvent.focus(within(list()!).getByRole("link", { name: "fix login / opus: Working" }));
    expect(stops()).toEqual(["fix login / opus: Working"]);
    unmount();

    await renderApp(<Held machines={machines()} />);
    expect(stops()).toEqual(["on the laptop / opus: Needs you"]);
  });

  it("walks the list with the arrows from the session that is open", async () => {
    await renderApp(<Held machines={machines()} selected="t2" />);
    fireEvent.click(button());

    const links = within(list()!).getAllByRole("link");
    expect(document.activeElement).toBe(links[2]);
    fireEvent.keyDown(links[2], { key: "ArrowUp" });
    expect(document.activeElement).toBe(links[1]);
    fireEvent.keyDown(links[1], { key: "End" });
    expect(document.activeElement).toBe(links.at(-1));
    fireEvent.keyDown(links.at(-1)!, { key: "Home" });
    expect(document.activeElement).toBe(links[0]);
  });

  it("has no Dock toggle when it is a page of its own, the phone's, and keeps the list as it is otherwise", async () => {
    await renderApp(<SessionList machines={machines()} page docked={false} focus={false} onDock={vi.fn()} onPick={vi.fn()} />);
    expect(list()).not.toBeNull();
    expect(screen.queryByRole("button", { name: /Dock|Undock/ })).toBeNull();
    expect(screen.queryByRole("button", { name: /close/i })).toBeNull();
    expect(labels("Needs you")).toEqual(["on the laptop / opus: Needs you"]);
  });

  describe("grouped by", () => {
    function grouped() {
      const records = [
        sample(ME, 1),
        workspace(ME, "w1", "one", { project: "p2" }),
        terminal(ME, "t1", "w1", "running"),
        workspace(ME, "w2", "two", { project: "p3" }),
        terminal(ME, "t2", "w2", "running"),
        terminal(ME, "t5", "w2", "exited", { exit_code: 0 }),
        workspace(OTHER, "w3", "three", { project: "p2" }),
        terminal(OTHER, "t3", "w3", "running"),
        session(OTHER, "s3", "w3", "t3", "waiting_for_you", { model: "opus" }),
        workspace(OTHER, "w4", "four", { project: "p3" }),
        terminal(OTHER, "t4", "w4", "running"),
      ];
      return fleet(
        records,
        settings({
          machines: [
            { id: ME, name: "studio", address: "", key: "" },
            { id: OTHER, name: "laptop", address: "", key: "" },
          ],
          projects: [
            { id: "p1", name: "demo", repo: "/tmp/demo.git" },
            { id: "p2", name: "Beta", repo: "/tmp/b.git" },
            { id: "p3", name: "alpha", repo: "/tmp/a.git" },
          ],
        }),
      );
    }
    const show = (machines = grouped()) => {
      const noop = () => {};
      return renderApp(
        <TerminalActions machines={machines} stale={false} onOpen={noop} onBeside={noop} onSteps={noop} onChanges={noop} onFind={noop} onNewSession={noop}>
          <SessionList machines={machines} docked focus={false} onDock={vi.fn()} onPick={vi.fn()} />
        </TerminalActions>,
      );
    };
    const choose = (by: string) => fireEvent.change(screen.getByRole("combobox", { name: "Group by" }), { target: { value: by } });
    const names = () => within(list()!).queryAllByRole("group").map((g) => g.getAttribute("aria-label"));
    const ids = (group: string) => within(within(list()!).getByRole("group", { name: group })).getAllByRole("link").map((l) => l.getAttribute("data-session"));
    const allIds = () => within(list()!).getAllByRole("link").map((l) => l.getAttribute("data-session"));
    const onMachines = { t1: "studio", t2: "studio", t5: "studio", t3: "laptop", t4: "laptop" };
    const machineOnEachRow = () => {
      for (const link of within(list()!).getAllByRole("link")) expect(link.textContent).toMatch(onMachines[link.getAttribute("data-session") as keyof typeof onMachines]);
    };

    it("offers Status, Project, Machine and None, with Status chosen and Clear N on Ended", async () => {
      await show();
      const select = screen.getByRole("combobox", { name: "Group by" }) as HTMLSelectElement;
      expect([...select.options].map((o) => o.textContent)).toEqual(["Status", "Project", "Machine", "None"]);
      expect(select.value).toBe("status");
      expect(names()).toEqual(["Needs you", "Ready", "Ended"]);
      expect(screen.getByRole("button", { name: "Clear 1" })).not.toBeNull();
    });

    it("shows the control in the floating list and in the phone's page", async () => {
      const { unmount } = await renderApp(<SessionList machines={grouped()} docked={false} focus={false} onDock={vi.fn()} onPick={vi.fn()} />);
      expect(screen.getByRole("combobox", { name: "Group by" })).not.toBeNull();
      unmount();
      await renderApp(<SessionList machines={grouped()} page docked={false} focus={false} onDock={vi.fn()} onPick={vi.fn()} />);
      expect(screen.getByRole("combobox", { name: "Group by" })).not.toBeNull();
    });

    it("by project keeps the Needs you row pinned first, then one group per project by name ignoring case, with counts and the machine name on each row", async () => {
      await show();
      choose("project");
      expect(names()).toEqual(["Needs you", "alpha", "Beta"]);
      expect(ids("Needs you")).toEqual(["t3"]);
      expect(ids("alpha")).toEqual(["t2", "t5", "t4"]);
      expect(ids("Beta")).toEqual(["t1"]);
      expect(within(screen.getByRole("group", { name: "alpha" })).getByText("3")).not.toBeNull();
      expect(within(screen.getByRole("group", { name: "Beta" })).getByText("1")).not.toBeNull();
      expect(screen.queryByRole("button", { name: /Clear/ })).toBeNull();
      machineOnEachRow();
    });

    it("by project keeps two projects with the same name in a group each", async () => {
      const records = [
        sample(ME, 1),
        workspace(ME, "w1", "one", { project: "p2" }),
        terminal(ME, "t1", "w1", "running"),
        workspace(ME, "w2", "two", { project: "p3" }),
        terminal(ME, "t2", "w2", "running"),
      ];
      const projects = [
        { id: "p1", name: "demo", repo: "/tmp/demo.git" },
        { id: "p2", name: "api", repo: "/tmp/b.git" },
        { id: "p3", name: "api", repo: "/tmp/a.git" },
      ];
      await show(fleet(records, settings({ projects })));
      choose("project");
      const groups = within(list()!).getAllByRole("group", { name: "api" });
      expect(groups.map((g) => within(g).getAllByRole("link").map((l) => l.getAttribute("data-session")))).toEqual([["t1"], ["t2"]]);
    });

    it("by machine keeps Needs you first, then a group per machine in the machines' order, without the machine name on the rows", async () => {
      await show();
      choose("machine");
      expect(names()).toEqual(["Needs you", "studio", "laptop"]);
      expect(ids("Needs you")).toEqual(["t3"]);
      expect(ids("studio")).toEqual(["t1", "t2", "t5"]);
      expect(ids("laptop")).toEqual(["t4"]);
      const studio = within(screen.getByRole("group", { name: "studio" }));
      for (const link of studio.getAllByRole("link")) expect(link.textContent).not.toMatch(/studio/);
      expect(within(screen.getByRole("group", { name: "Needs you" })).getByRole("link").textContent).toMatch(/laptop/);
      expect(screen.queryByRole("button", { name: /Clear/ })).toBeNull();
    });

    it("by none keeps Needs you first, then every other row in one list with no header and the machine name on each row", async () => {
      await show();
      choose("none");
      expect(names()).toEqual(["Needs you"]);
      expect(allIds()).toEqual(["t3", "t1", "t2", "t5", "t4"]);
      machineOnEachRow();
      expect(screen.queryByRole("button", { name: /Clear/ })).toBeNull();
      expect(screen.queryByText("Ready")).toBeNull();
    });

    it("leaves out empty groups, Needs you included, under Project, Machine and None", async () => {
      const studio = { id: ME, name: "studio", address: "", key: "" };
      const laptop = { id: OTHER, name: "laptop", address: "", key: "" };
      const pinned = fleet(
        [
          sample(ME, 1),
          workspace(ME, "w1", "one"),
          terminal(ME, "t1", "w1", "running"),
          workspace(OTHER, "w3", "three"),
          terminal(OTHER, "t3", "w3", "running"),
          session(OTHER, "s3", "w3", "t3", "waiting_for_you", { model: "opus" }),
        ],
        settings({ machines: [studio, laptop] }),
      );
      const { unmount } = await show(pinned);
      choose("machine");
      expect(names()).toEqual(["Needs you", "studio"]);
      unmount();

      const calm = fleet([sample(ME, 1), workspace(ME, "w1", "one"), terminal(ME, "t1", "w1", "running")], settings({ machines: [studio, laptop] }));
      await show(calm);
      for (const by of ["project", "machine", "none"]) {
        choose(by);
        expect(within(list()!).queryByRole("group", { name: "Needs you" })).toBeNull();
        expect(allIds()).toEqual(["t1"]);
      }
      expect(names()).toEqual([]);
    });

    it("has no Clear N under Project, even on a project named Ended", async () => {
      const ended = fleet(
        [sample(ME, 1), workspace(ME, "w1", "one", { project: "p9" }), terminal(ME, "t9", "w1", "exited", { exit_code: 0 })],
        settings({ projects: [{ id: "p9", name: "Ended", repo: "/tmp/e.git" }] }),
      );
      await show(ended);
      expect(screen.getByRole("button", { name: "Clear 1" })).not.toBeNull();
      choose("project");
      expect(names()).toEqual(["Ended"]);
      expect(screen.queryByRole("button", { name: /Clear/ })).toBeNull();
    });

    it("walks the rows across groups in the order shown", async () => {
      await show();
      choose("project");
      const links = within(list()!).getAllByRole("link");
      links[0].focus();
      fireEvent.keyDown(links[0], { key: "ArrowDown" });
      expect(document.activeElement).toBe(links[1]);
      expect(links.map((l) => l.getAttribute("data-session"))).toEqual(["t3", "t2", "t5", "t4", "t1"]);
    });

    it("keeps the choice in this browser under foundry.sessions.groupBy and opens with it", async () => {
      const first = await show();
      choose("machine");
      expect(localStorage.getItem("foundry.sessions.groupBy")).toBe("machine");
      first.unmount();
      await show();
      expect((screen.getByRole("combobox", { name: "Group by" }) as HTMLSelectElement).value).toBe("machine");
      expect(names()).toEqual(["Needs you", "studio", "laptop"]);
    });

    it("reads an unknown stored value as Status", async () => {
      localStorage.setItem("foundry.sessions.groupBy", "colour");
      await show();
      expect((screen.getByRole("combobox", { name: "Group by" }) as HTMLSelectElement).value).toBe("status");
      expect(names()).toEqual(["Needs you", "Ready", "Ended"]);
    });

    describe("collapsing a group", () => {
      afterEach(() => vi.unstubAllGlobals());
      const group = (name: string) => within(list()!).getByRole("group", { name });
      const toggle = (name: string) => within(group(name)).getByRole("button", { name: new RegExp(`^${name} \\d+$`) });
      const toggles = () => [...list()!.querySelectorAll("[aria-expanded]")].map((t) => t.closest("[role=group]")?.getAttribute("aria-label"));
      const rowsIn = (name: string) => within(group(name)).queryAllByRole("link").map((l) => l.getAttribute("data-session"));
      const total = () => within(list()!).getByRole("heading", { name: "Sessions" }).nextElementSibling?.textContent;
      const chevron = (name: string) => toggle(name).querySelector("svg")!;
      const stored = () => JSON.parse(localStorage.getItem("foundry.sessions.collapsed") ?? "null") as unknown;

      it("makes every header but Needs you a button that collapses and expands its group's rows on a click, Enter or Space, its chevron pointing right or down", async () => {
        await show();
        expect(toggles()).toEqual(["Ready", "Ended"]);
        expect(within(group("Needs you")).queryByRole("button")).toBeNull();

        const ready = toggle("Ready");
        expect(ready.tagName).toBe("BUTTON");
        expect(ready.getAttribute("type")).toBe("button");
        expect(ready.getAttribute("aria-expanded")).toBe("true");
        const controlled = document.getElementById(ready.getAttribute("aria-controls")!)!;
        expect(group("Ready").contains(controlled)).toBe(true);
        expect(within(controlled).getAllByRole("link").map((l) => l.getAttribute("data-session"))).toEqual(["t1", "t2", "t4"]);
        expect(chevron("Ready").classList.contains("rotate-90")).toBe(true);
        expect(chevron("Ready").getAttribute("aria-hidden")).toBe("true");

        fireEvent.click(ready);
        expect(toggle("Ready").getAttribute("aria-expanded")).toBe("false");
        expect(rowsIn("Ready")).toEqual([]);
        expect(toggle("Ready").textContent).toMatch(/Ready\s*3/);
        expect(chevron("Ready").classList.contains("rotate-90")).toBe(false);
        expect(total()).toBe("5");
        expect(rowsIn("Ended")).toEqual(["t5"]);

        expect(fireEvent.keyDown(toggle("Ready"), { key: "Enter" })).toBe(false);
        expect(toggle("Ready").getAttribute("aria-expanded")).toBe("true");
        expect(rowsIn("Ready")).toEqual(["t1", "t2", "t4"]);

        expect(fireEvent.keyDown(toggle("Ready"), { key: " " })).toBe(false);
        expect(fireEvent.keyUp(toggle("Ready"), { key: " " })).toBe(false);
        expect(toggle("Ready").getAttribute("aria-expanded")).toBe("false");
        expect(rowsIn("Ready")).toEqual([]);
        expect(fireEvent.keyDown(toggle("Ready"), { key: "a" })).toBe(true);
        expect(toggle("Ready").getAttribute("aria-expanded")).toBe("false");
        fireEvent.click(toggle("Ready"));
        expect(rowsIn("Ready")).toEqual(["t1", "t2", "t4"]);
      });

      it("gives a toggle to each project and machine group but never to Needs you, and none to None's list", async () => {
        await show();
        choose("project");
        expect(toggles()).toEqual(["alpha", "Beta"]);
        fireEvent.click(toggle("alpha"));
        expect(rowsIn("alpha")).toEqual([]);
        expect(rowsIn("Needs you")).toEqual(["t3"]);
        expect(total()).toBe("5");

        choose("machine");
        expect(toggles()).toEqual(["studio", "laptop"]);
        fireEvent.click(toggle("laptop"));
        expect(rowsIn("laptop")).toEqual([]);
        expect(toggle("laptop").textContent).toMatch(/laptop\s*1/);
        expect(rowsIn("Needs you")).toEqual(["t3"]);

        choose("none");
        expect(toggles()).toEqual([]);
        expect(within(list()!).getAllByRole("link").map((l) => l.getAttribute("data-session"))).toEqual(["t3", "t1", "t2", "t5", "t4"]);
      });

      it("never collapses Needs you, even with a project of that name collapsed", async () => {
        localStorage.setItem("foundry.sessions.collapsed", JSON.stringify({ status: ["Needs you"], project: ["Needs you"], machine: ["Needs you"] }));
        await show();
        for (const by of ["status", "project", "machine"]) {
          choose(by);
          expect(rowsIn("Needs you")).toEqual(["t3"]);
          expect(within(group("Needs you")).queryByRole("button")).toBeNull();
        }
      });

      it("collapses a project named Needs you while the Needs you group stays open", async () => {
        localStorage.setItem("foundry.sessions.collapsed", JSON.stringify({ project: ["Needs you"] }));
        localStorage.setItem("foundry.sessions.groupBy", "project");
        const records = [
          sample(ME, 1),
          workspace(ME, "w1", "one", { project: "p4" }),
          terminal(ME, "t1", "w1", "running"),
          workspace(OTHER, "w3", "three", { project: "p2" }),
          terminal(OTHER, "t3", "w3", "running"),
          session(OTHER, "s3", "w3", "t3", "waiting_for_you", { model: "opus" }),
        ];
        const projects = [
          { id: "p1", name: "demo", repo: "/tmp/demo.git" },
          { id: "p2", name: "Beta", repo: "/tmp/b.git" },
          { id: "p4", name: "Needs you", repo: "/tmp/n.git" },
        ];
        await show(fleet(records, settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }, { id: OTHER, name: "laptop", address: "", key: "" }], projects })));
        const [pinned, project] = within(list()!).getAllByRole("group", { name: "Needs you" });
        expect(within(pinned).queryByRole("button")).toBeNull();
        expect(within(pinned).getAllByRole("link").map((l) => l.getAttribute("data-session"))).toEqual(["t3"]);
        expect(within(project).getByRole("button", { name: "Needs you 1" }).getAttribute("aria-expanded")).toBe("false");
        expect(within(project).queryAllByRole("link")).toEqual([]);
      });

      it("keeps Clear N on a collapsed Ended working, without toggling the group", async () => {
        const closed: string[] = [];
        vi.stubGlobal(
          "fetch",
          vi.fn(async (url: string) => {
            if (!url.endsWith("/close")) return json(200, {});
            closed.push(url);
            return new Response(null, { status: 204 });
          }),
        );
        await show();
        fireEvent.click(toggle("Ended"));
        expect(rowsIn("Ended")).toEqual([]);

        fireEvent.click(within(group("Ended")).getByRole("button", { name: "Clear 1" }));
        await waitFor(() => expect(closed).toEqual(["/api/terminals/t5/close"]));
        expect(toggle("Ended").getAttribute("aria-expanded")).toBe("false");
        expect(rowsIn("Ended")).toEqual([]);
        expect(stored()).toEqual({ status: ["Ended"] });
      });

      it("starts every group expanded, and keeps each grouping's collapsed groups in this browser under foundry.sessions.collapsed", async () => {
        const first = await show();
        expect(toggles().map((name) => toggle(name!).getAttribute("aria-expanded"))).toEqual(["true", "true"]);
        expect(localStorage.getItem("foundry.sessions.collapsed")).toBeNull();

        fireEvent.click(toggle("Ended"));
        expect(stored()).toEqual({ status: ["Ended"] });
        choose("project");
        expect(toggle("alpha").getAttribute("aria-expanded")).toBe("true");
        fireEvent.click(toggle("alpha"));
        expect(stored()).toEqual({ status: ["Ended"], project: ["alpha"] });
        choose("status");
        expect(rowsIn("Ended")).toEqual([]);
        expect(rowsIn("Ready")).toEqual(["t1", "t2", "t4"]);
        first.unmount();

        await show();
        expect(rowsIn("Ended")).toEqual([]);
        expect(toggle("Ended").getAttribute("aria-expanded")).toBe("false");
        expect(rowsIn("Ready")).toEqual(["t1", "t2", "t4"]);
        choose("project");
        expect(rowsIn("alpha")).toEqual([]);
        expect(rowsIn("Beta")).toEqual(["t1"]);
        choose("machine");
        expect(rowsIn("studio")).toEqual(["t1", "t2", "t5"]);

        fireEvent.click(toggle("studio"));
        choose("project");
        fireEvent.click(toggle("alpha"));
        expect(stored()).toEqual({ status: ["Ended"], project: [], machine: ["studio"] });
      });

      it("reads a missing or malformed stored value as nothing collapsed", async () => {
        for (const value of ["not json", "[\"Ended\"]", "\"Ended\"", "null", JSON.stringify({ status: "Ended" }), JSON.stringify({ status: [3, null] }), JSON.stringify({ status: 5 }), JSON.stringify({ status: {} }), JSON.stringify({ status: true })]) {
          localStorage.setItem("foundry.sessions.collapsed", value);
          const view = await show();
          expect(rowsIn("Ready")).toEqual(["t1", "t2", "t4"]);
          expect(rowsIn("Ended")).toEqual(["t5"]);
          view.unmount();
        }
        localStorage.setItem("foundry.sessions.collapsed", JSON.stringify({ status: "Ended", project: ["alpha"] }));
        await show();
        expect(rowsIn("Ended")).toEqual(["t5"]);
        choose("project");
        expect(rowsIn("alpha")).toEqual([]);
      });

      it("leaves a collapsed group's rows out of the arrow, Home and End walk, and puts the one Tab stop on the first row shown when the open row is hidden", async () => {
        localStorage.setItem("foundry.sessions.collapsed", JSON.stringify({ status: ["Ready"] }));
        const first = await renderApp(<SessionList machines={grouped()} selected="t2" docked focus={false} onDock={vi.fn()} onPick={vi.fn()} />);
        let links = within(list()!).getAllByRole("link");
        expect(links.map((l) => l.getAttribute("data-session"))).toEqual(["t3", "t5"]);
        expect(document.activeElement).toBe(document.body);
        expect(links.filter((l) => l.tabIndex === 0)).toEqual([links[0]]);
        first.unmount();

        await renderApp(<SessionList machines={grouped()} selected="t2" docked focus onDock={vi.fn()} onPick={vi.fn()} />);
        links = within(list()!).getAllByRole("link");
        expect(document.activeElement).toBe(links[0]);

        fireEvent.keyDown(links[0], { key: "ArrowDown" });
        expect(document.activeElement).toBe(links[1]);
        fireEvent.keyDown(links[1], { key: "ArrowDown" });
        expect(document.activeElement).toBe(links[1]);
        fireEvent.keyDown(links[1], { key: "Home" });
        expect(document.activeElement).toBe(links[0]);
        fireEvent.keyDown(links[0], { key: "End" });
        expect(document.activeElement).toBe(links[1]);

        fireEvent.click(toggle("Ready"));
        expect(within(list()!).getAllByRole("link").filter((l) => l.tabIndex === 0).map((l) => l.getAttribute("data-session"))).toEqual(["t5"]);
      });

      it("keeps a group collapsed when it empties and comes back", async () => {
        const full = grouped();
        const without = fleet(
          [
            sample(ME, 1),
            workspace(ME, "w1", "one", { project: "p2" }),
            terminal(ME, "t1", "w1", "running"),
            workspace(OTHER, "w3", "three", { project: "p2" }),
            terminal(OTHER, "t3", "w3", "running"),
            session(OTHER, "s3", "w3", "t3", "waiting_for_you", { model: "opus" }),
          ],
          settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }, { id: OTHER, name: "laptop", address: "", key: "" }] }),
        );
        function Changing() {
          const [machines, setMachines] = useState(full);
          return (
            <>
              <button type="button" onClick={() => setMachines(machines === full ? without : full)}>
                Change
              </button>
              <SessionList machines={machines} docked focus={false} onDock={vi.fn()} onPick={vi.fn()} />
            </>
          );
        }
        await renderApp(<Changing />);
        fireEvent.click(toggle("Ended"));
        fireEvent.click(screen.getByRole("button", { name: "Change" }));
        expect(names()).toEqual(["Needs you", "Ready"]);
        fireEvent.click(screen.getByRole("button", { name: "Change" }));
        expect(names()).toEqual(["Needs you", "Ready", "Ended"]);
        expect(toggle("Ended").getAttribute("aria-expanded")).toBe("false");
        expect(rowsIn("Ended")).toEqual([]);
      });
    });

    describe("two open Sessions views", () => {
      afterEach(() => vi.restoreAllMocks());
      const both = () => {
        const machines = grouped();
        return renderApp(
          <>
            <SessionList machines={machines} docked focus={false} onDock={vi.fn()} onPick={vi.fn()} />
            <SessionList machines={machines} page docked={false} focus={false} onPick={vi.fn()} />
          </>,
        );
      };
      const views = () => screen.getAllByRole("region", { name: "Sessions" });
      const header = (view: HTMLElement, name: string) => within(within(view).getByRole("group", { name })).getByRole("button", { name: new RegExp(`^${name} \\d+$`) });
      const expanded = (view: HTMLElement, name: string) => header(view, name).getAttribute("aria-expanded");
      const groupBy = (view: HTMLElement) => within(view).getByRole("combobox", { name: "Group by" }) as HTMLSelectElement;
      const pick = (view: HTMLElement, by: string) => fireEvent.change(groupBy(view), { target: { value: by } });
      const stored = () => JSON.parse(localStorage.getItem("foundry.sessions.collapsed") ?? "null") as unknown;

      it("keeps a group one view collapsed when the other collapses a different group, and shows both collapsed in each", async () => {
        await both();
        const [docked, page] = views();
        fireEvent.click(header(docked, "Ready"));
        expect(expanded(page, "Ready")).toBe("false");
        fireEvent.click(header(page, "Ended"));
        expect(stored()).toEqual({ status: ["Ready", "Ended"] });
        for (const view of views()) {
          expect(expanded(view, "Ready")).toBe("false");
          expect(expanded(view, "Ended")).toBe("false");
        }
        fireEvent.click(header(page, "Ready"));
        expect(stored()).toEqual({ status: ["Ended"] });
        expect(expanded(docked, "Ready")).toBe("true");
      });

      it("keeps a Group by choice made in one view when the other then collapses a group", async () => {
        await both();
        const [docked, page] = views();
        fireEvent.click(header(page, "Ended"));
        pick(docked, "project");
        expect(groupBy(page).value).toBe("project");
        fireEvent.click(header(page, "alpha"));
        expect(localStorage.getItem("foundry.sessions.groupBy")).toBe("project");
        expect(stored()).toEqual({ status: ["Ended"], project: ["alpha"] });
        for (const view of views()) {
          expect(groupBy(view).value).toBe("project");
          expect(expanded(view, "alpha")).toBe("false");
          expect(expanded(view, "Beta")).toBe("true");
        }
        pick(page, "status");
        expect(groupBy(docked).value).toBe("status");
        expect(expanded(docked, "Ended")).toBe("false");
      });

      const fromAnotherTab = (key: string | null, value?: string) =>
        act(() => {
          if (key !== null && value !== undefined) localStorage.setItem(key, value);
          window.dispatchEvent(new StorageEvent("storage", { key }));
        });

      it("picks up a Group by choice another tab saved", async () => {
        await both();
        fromAnotherTab("foundry.sessions.groupBy", "machine");
        for (const view of views()) {
          expect(groupBy(view).value).toBe("machine");
          expect(expanded(view, "studio")).toBe("true");
        }
      });

      it("picks up groups another tab collapsed", async () => {
        await both();
        fromAnotherTab("foundry.sessions.collapsed", JSON.stringify({ status: ["Ready"] }));
        for (const view of views()) {
          expect(groupBy(view).value).toBe("status");
          expect(expanded(view, "Ready")).toBe("false");
          expect(expanded(view, "Ended")).toBe("true");
        }
      });

      it("rereads both choices when another tab clears this browser's storage, and ignores a change to any other key", async () => {
        localStorage.setItem("foundry.sessions.groupBy", "project");
        localStorage.setItem("foundry.sessions.collapsed", JSON.stringify({ project: ["alpha"], status: ["Ready"] }));
        await both();
        act(() => {
          localStorage.setItem("foundry.sessions.groupBy", "machine");
          localStorage.setItem("foundry.sessions.collapsed", JSON.stringify({ machine: ["studio"] }));
        });
        fromAnotherTab("foundry.sessions", "docked");
        for (const view of views()) {
          expect(groupBy(view).value).toBe("project");
          expect(expanded(view, "alpha")).toBe("false");
        }
        act(() => localStorage.clear());
        fromAnotherTab(null);
        for (const view of views()) {
          expect(groupBy(view).value).toBe("status");
          expect(expanded(view, "Ready")).toBe("true");
          expect(expanded(view, "Ended")).toBe("true");
        }
      });

      it("collapses onto what is stored now, even when another tab's change has not been announced yet", async () => {
        await both();
        const [, page] = views();
        localStorage.setItem("foundry.sessions.collapsed", JSON.stringify({ status: ["Ready"], project: ["alpha"] }));
        fireEvent.click(header(page, "Ended"));
        expect(stored()).toEqual({ status: ["Ready", "Ended"], project: ["alpha"] });
        for (const view of views()) {
          expect(expanded(view, "Ready")).toBe("false");
          expect(expanded(view, "Ended")).toBe("false");
        }
      });

      it("folds groups and changes Group by in the view used when this browser will not store them, leaving the other view as it was", async () => {
        vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
          throw new Error("QuotaExceededError");
        });
        await both();
        const [docked, page] = views();
        fireEvent.click(header(docked, "Ready"));
        fireEvent.click(header(docked, "Ended"));
        fireEvent.click(header(docked, "Ready"));
        expect(expanded(docked, "Ready")).toBe("true");
        expect(expanded(docked, "Ended")).toBe("false");
        pick(docked, "project");
        expect(groupBy(docked).value).toBe("project");
        fireEvent.click(header(docked, "alpha"));
        expect(expanded(docked, "alpha")).toBe("false");
        expect(groupBy(page).value).toBe("status");
        expect(expanded(page, "Ended")).toBe("true");
        fireEvent.click(header(page, "Ready"));
        expect(expanded(page, "Ready")).toBe("false");
        expect(expanded(docked, "alpha")).toBe("false");
        expect(localStorage.getItem("foundry.sessions.collapsed")).toBeNull();
      });

      it("keeps a Group by choice this browser would not store when a collapse is then stored", async () => {
        const set = Storage.prototype.setItem;
        vi.spyOn(Storage.prototype, "setItem").mockImplementation(function (this: Storage, key: string, value: string) {
          if (key === "foundry.sessions.groupBy") throw new Error("QuotaExceededError");
          set.call(this, key, value);
        });
        await both();
        const [docked, page] = views();
        pick(docked, "project");
        fireEvent.click(header(docked, "alpha"));
        expect(stored()).toEqual({ project: ["alpha"] });
        expect(groupBy(docked).value).toBe("project");
        expect(expanded(docked, "alpha")).toBe("false");
        expect(groupBy(page).value).toBe("status");
      });

      it("keeps a group this browser would not store as collapsed when a Group by change is then stored", async () => {
        const set = Storage.prototype.setItem;
        vi.spyOn(Storage.prototype, "setItem").mockImplementation(function (this: Storage, key: string, value: string) {
          if (key === "foundry.sessions.collapsed") throw new Error("QuotaExceededError");
          set.call(this, key, value);
        });
        await both();
        const [docked, page] = views();
        fireEvent.click(header(docked, "Ended"));
        pick(page, "project");
        pick(page, "status");
        expect(localStorage.getItem("foundry.sessions.groupBy")).toBe("status");
        expect(expanded(docked, "Ended")).toBe("false");
        expect(expanded(page, "Ended")).toBe("true");
      });
    });
  });
});
