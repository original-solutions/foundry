import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useLocation } from "@tanstack/react-router";
import type { FactoryWaiting, Project } from "./api";
import { forgetExperiments } from "./experiments";
import { emptyState, type MachineView } from "./fleet";
import { forgetColumn, inView } from "./flow/columnInView";
import { DETAILED_SESSIONS_SINCE } from "./generated/limits";
import { clearFlowFilter, setFlowFilter } from "./flow/filter";
import { COLUMNS, type Column, type FlowBoard, type FlowCard } from "./flow/place";
import { FlowBoardContext } from "./flow/useFlowBoard";
import { filledLinkButton, linkButton } from "./Modal";
import { SettingsLabs } from "./SettingsLabs";
import type { PageProps } from "./SettingsRow";
import { pageProps, renderApp } from "./test-utils";

const Path = () => <output aria-label="path">{useLocation().pathname}</output>;

const show = (path = "/settings/labs") =>
  renderApp(
    <>
      <SettingsLabs {...pageProps()} />
      <Path />
    </>,
    path,
  );

const entry = (issue: number, after: number[] = [], extra: Partial<FactoryWaiting> = {}, project = "p1"): FlowCard => ({
  key: `${project}#${issue}`,
  kind: "ready",
  column: "next",
  project,
  issue,
  title: `issue ${issue}`,
  ready: { issue, title: `issue ${issue}`, reason: "ready", run: null, blocked_by: after.map((number) => ({ number })), ...extra },
  blocked: after.length > 0,
  workspaces: [],
  terminals: [],
  items: [],
  feedbackWaiting: false,
  dead: false,
  waitsForGateSlot: false,
});

const projects: Project[] = [
  { id: "p1", name: "one", repo: "https://github.com/o/one" },
  { id: "p2", name: "two", repo: "https://github.com/o/two" },
];

const started = (issue: number, column: Column, project = "p1"): FlowCard => ({ ...entry(issue, [], {}, project), key: `o__r__${issue}__1`, kind: "run", column, ready: undefined });

const showWith = (next: FlowCard[], rest: Partial<FlowBoard["columns"]> = {}) => {
  const columns = Object.fromEntries(COLUMNS.map((id) => [id, id === "next" ? next : (rest[id] ?? [])])) as unknown as FlowBoard["columns"];
  return renderApp(
    <FlowBoardContext.Provider value={{ columns, offBoard: [] }}>
      <SettingsLabs {...pageProps({ state: { ...emptyState, synced: true, settings: { ...emptyState.settings, projects } } })} />
    </FlowBoardContext.Provider>,
    "/settings/labs",
  );
};

const card = () => screen.getByRole("region", { name: "What this unlocks" });
const toggle = () => screen.getByRole<HTMLInputElement>("switch", { name: "What this unlocks" });
const open = () => within(card()).getByRole("link", { name: "Open the board" });

beforeEach(() => {
  localStorage.clear();
  forgetExperiments();
  forgetColumn();
  clearFlowFilter();
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("the Labs page", () => {
  it("says what Labs is, how many experiments are on, and whom a choice reaches", async () => {
    await show();
    const page = screen.getByRole("region", { name: "Labs" });
    expect(within(page).getByRole("heading", { level: 2 }).textContent).toBe("Labs");
    expect(within(page).getByText("Try new features before they change Foundry for everyone. Every experiment starts off and can be turned off at any time.")).toBeDefined();
    expect(within(page).getByText("0 of 2 enabled")).toBeDefined();
    expect(within(page).getByText("Your choice applies only to this browser. Other people and machines keep their own settings.")).toBeDefined();
  });

  it("offers What this unlocks, off by default", async () => {
    await show();
    expect(within(card()).getByText("UP NEXT")).toBeDefined();
    expect(within(card()).getByText("See which waiting issues can start when a task finishes. This won’t change priorities or queue order.")).toBeDefined();
    expect(toggle().checked).toBe(false);
    expect(within(card()).getByText("Off")).toBeDefined();
    expect(within(card()).getByText("Off by default")).toBeDefined();
    expect(within(card()).getByText("Turn on to see the issue names below each blocker on the board.")).toBeDefined();
  });

  it("turns on at once, in this browser and with no request", async () => {
    const fetched = vi.fn();
    vi.stubGlobal("fetch", fetched);
    await show();
    fireEvent.click(toggle());
    expect(localStorage.getItem("foundry.labs")).toBe('{"unlocks":true}');
    expect(toggle().checked).toBe(true);
    expect(screen.getByText("1 of 2 enabled")).toBeDefined();
    expect(within(card()).getByText("On")).toBeDefined();
    expect(within(card()).getByText("Preview enabled")).toBeDefined();
    expect(within(card()).getByText("Open the board to see the issue names below each blocker.")).toBeDefined();
    expect(within(card()).queryByText("Off by default")).toBeNull();
    fireEvent.click(toggle());
    expect(screen.getByText("0 of 2 enabled")).toBeDefined();
    expect(fetched).not.toHaveBeenCalled();
  });

  it("still turns on when the browser refuses storage", async () => {
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new DOMException("refused", "SecurityError");
    });
    await show();
    fireEvent.click(toggle());
    expect(screen.getByText("1 of 2 enabled")).toBeDefined();
  });

  it("draws the sample hidden from screen readers, behind one sentence", async () => {
    await show();
    expect(within(card()).getByText("PREVIEW")).toBeDefined();
    const drawing = card().querySelector("[data-drawing]")!;
    expect(drawing.getAttribute("aria-hidden")).toBe("true");
    for (const text of ["#2411", "API reference access rules", "Up next", "After #2411", "When #2411 finishes", "#2424", "Publish the API reference", "#2427", "Test guest access"]) expect(drawing.textContent).toContain(text);
    expect(within(card()).getByText("Sample: when #2411 API reference access rules finishes, #2424 Publish the API reference and #2427 Test guest access are ready next.")).toBeDefined();
  });

  it("draws what is ready next in the Personal colour while off and in green while on, and Up next in the Personal colour always", async () => {
    await show();
    const lines = () => card().querySelector("[data-drawing-lines]")!.className;
    const upNext = () => within(card()).getByText("Up next").className;
    expect(lines()).toContain("text-(--set-personal)");
    expect(upNext()).toContain("text-(--set-personal)");
    fireEvent.click(toggle());
    expect(lines()).toContain("text-(--set-ok-text)");
    expect(lines()).not.toContain("--set-personal");
    expect(upNext()).toContain("text-(--set-personal)");
  });

  it("turns the switch and its words green while on", async () => {
    await show();
    const track = () => card().querySelector("[data-switch-track]")!.className;
    expect(track()).toContain("border-(--set-dim)");
    fireEvent.click(toggle());
    expect(track()).toContain("border-(--set-ok-text)");
    expect(within(card()).getByText("On").className).toContain("text-(--set-ok-text)");
    expect(within(card()).getByText("Preview enabled").className).toContain("text-(--set-ok-text)");
  });

  it("outlines Open the board while off and fills it while on", async () => {
    await show();
    expect(open().className).toContain(linkButton);
    expect(open().className).not.toContain("bg-(--set-accent)");
    fireEvent.click(toggle());
    expect(open().className).toContain(filledLinkButton);
    expect(open().className).toContain("bg-(--set-accent)");
  });

  it("opens Flow at Up next when no card has names, where a phone otherwise opens on another column", async () => {
    await show();
    expect(inView(["merge", "next"])).toBe("merge");
    fireEvent.click(open());
    await waitFor(() => expect(screen.getByLabelText("path").textContent).toBe("/"));
    expect(inView(["merge", "next"])).toBe("next");
    expect(inView(["merge", "next", "building"])).toBe("next");
  });

  it("lands on the switch from Jump to", async () => {
    await show("/settings/labs#unlocks");
    await waitFor(() => expect(document.activeElement).toBe(toggle()));
  });

  describe("Click away to close", () => {
    const away = () => screen.getByRole("region", { name: "Click away to close" });
    const flip = () => screen.getByRole<HTMLInputElement>("switch", { name: "Click away to close" });
    const board = () => within(away()).getByRole("link", { name: "Open the board" });

    it("comes after What this unlocks, off by default", async () => {
      await show();
      expect(screen.getAllByRole("heading", { level: 3 }).map((h) => h.textContent)).toEqual(["What this unlocks", "Click away to close", "On every machine"]);
      expect(within(away()).getByText("Close a card’s peek by clicking empty space on the board. Esc and the close button still work.")).toBeDefined();
      expect(flip().checked).toBe(false);
      expect(within(away()).getByText("Off by default")).toBeDefined();
      expect(within(away()).getByText("Turn on to close a card's peek by clicking empty space on the board.")).toBeDefined();
    });

    it("turns on by itself, and counts beside the first", async () => {
      await show();
      fireEvent.click(flip());
      expect(localStorage.getItem("foundry.labs")).toBe('{"clickAway":true}');
      expect(toggle().checked).toBe(false);
      expect(screen.getByText("1 of 2 enabled")).toBeDefined();
      expect(within(away()).getByText("Preview enabled")).toBeDefined();
      expect(within(away()).getByText("Click empty space on the board to close a card's peek.")).toBeDefined();
      fireEvent.click(toggle());
      expect(screen.getByText("2 of 2 enabled")).toBeDefined();
    });

    it("draws its sample hidden from screen readers, behind one sentence", async () => {
      await show();
      expect(away().querySelector("[data-drawing]")!.getAttribute("aria-hidden")).toBe("true");
      const said = away().querySelector("[data-testid=labs-preview] .sr-only")!;
      expect(said.textContent).toBe("Sample: a click on empty space between the board's columns closes the peek at #2411 API reference access rules.");
      expect(said.closest("[aria-hidden]")).toBeNull();
    });

    it("draws the click in the Personal colour while off and in green while on", async () => {
      await show();
      const mark = () => away().querySelector("[data-drawing-click]")!.className;
      expect(mark()).toContain("text-(--set-personal)");
      fireEvent.click(flip());
      expect(mark()).toContain("text-(--set-ok-text)");
      expect(mark()).not.toContain("--set-personal");
    });

    it("opens the board, from an outlined link while off and a filled one while on", async () => {
      await show();
      expect(board().className).toContain(linkButton);
      fireEvent.click(flip());
      expect(board().className).toContain(filledLinkButton);
      fireEvent.click(board());
      await waitFor(() => expect(screen.getByLabelText("path").textContent).toBe("/"));
      expect(inView(["merge", "next"])).toBe("merge");
    });

    it("lands on its switch from Jump to", async () => {
      await show("/settings/labs#clickAway");
      await waitFor(() => expect(document.activeElement).toBe(flip()));
    });
  });

  describe("while the experiment is on, the line below Preview enabled", () => {
    const ANY = "Open the board to see the issue names below each blocker.";
    const under = (issue: number) => `Open the board to see the issues under #${issue}.`;
    const says = (line: string) => {
      fireEvent.click(toggle());
      expect(within(card()).getByText(/^Open the board to see/).textContent).toBe(line);
    };

    it("names the first issue in Up next that other issues wait on", async () => {
      await showWith([entry(7), entry(8), entry(9), entry(10, [9]), entry(11, [8])]);
      says(under(8));
    });

    it("names no issue when none in Up next waits on another", async () => {
      await showWith([entry(7), entry(8)]);
      says(ANY);
    });

    it("passes over a blocker that itself waits, and one whose waiting issues are postponed", async () => {
      await showWith([entry(7), entry(8, [5]), entry(9, [8]), entry(10, [7], { postponed: true })]);
      says(ANY);
    });

    it("passes over a blocker only another project's issues wait on", async () => {
      await showWith([entry(7), entry(11, [], { blocked_by: [{ number: 7, repo: "o/one" }] }, "p2")]);
      says(ANY);
    });

    it("passes over a blocker the column keeps behind its More row", async () => {
      await showWith([...Array.from({ length: 30 }, (_, at) => entry(at + 1)), entry(40, [30])]);
      says(ANY);
    });

    it("passes over a blocker that only a wide screen shows, on a phone", async () => {
      const queue = [...Array.from({ length: 10 }, (_, at) => entry(at + 1)), entry(40, [8])];
      const { unmount } = await showWith(queue);
      says(under(8));
      unmount();
      localStorage.clear();
      forgetExperiments();
      vi.stubGlobal("matchMedia", (media: string) => ({ matches: false, media, addEventListener: () => {}, removeEventListener: () => {} }));
      await showWith(queue);
      says(ANY);
    });

    it("passes over a blocker that Flow's filter hides", async () => {
      setFlowFilter({ project: "p2" });
      await showWith([entry(7), entry(8, [7]), entry(9, [], {}, "p2"), entry(10, [9], {}, "p2")]);
      says(under(9));
    });

    describe("for a blocker outside Up next", () => {
      const waiting = [entry(20, [11]), entry(21, [12]), entry(22, [13]), entry(23, [14])];
      const board = { building: [started(11, "building")], gate: [started(12, "gate")], merge: [started(13, "merge")], need: [started(14, "need")] };
      const lands = async (column: Column) => {
        fireEvent.click(open());
        await waitFor(() => expect(inView([...COLUMNS])).toBe(column));
      };

      it.each<[string, number, Column, FlowCard[], Partial<FlowBoard["columns"]>]>([
        ["Up next before the rest", 7, "next", [entry(7), entry(8, [7]), ...waiting], board],
        ["Building before Gate", 11, "building", waiting, board],
        ["Gate before Ready for merge", 12, "gate", waiting, { ...board, building: [] }],
        ["Ready for merge before Need you", 13, "merge", waiting, { ...board, building: [], gate: [] }],
        ["Need you last", 14, "need", waiting, { need: board.need }],
      ])("names %s, and the button opens its column", async (_, issue, column, next, rest) => {
        await showWith(next, rest);
        says(under(issue));
        await lands(column);
      });

      it("opens Up next once the experiment is off again, where the blocker's column shows no names", async () => {
        await showWith(waiting, board);
        fireEvent.click(toggle());
        fireEvent.click(toggle());
        expect(toggle().checked).toBe(false);
        await lands("next");
      });

      it("counts an issue that waits behind Flow's filter, and passes over a blocker the filter hides", async () => {
        setFlowFilter({ project: "p1", machine: "m1" });
        const on = (card: FlowCard, machine: string): FlowCard => ({ ...card, run: { item: { run: card.key, machine } as never } });
        await showWith(waiting, { building: [on(started(11, "building"), "m2")], gate: [on(started(12, "gate"), "m1")] });
        says(under(12));
      });

      it("passes over a blocker only another project's issues wait on", async () => {
        await showWith([entry(20, [], { blocked_by: [{ number: 11, repo: "o/one" }] }, "p2")], { building: board.building });
        says(ANY);
        await lands("next");
      });

      it("passes over a Building card the column keeps behind its More row", async () => {
        const before = Array.from({ length: 6 }, (_, at) => started(at + 1, "building"));
        await showWith(waiting, { building: [...before, started(11, "building")], gate: board.gate });
        says(under(12));
      });

      it("names the last Building card the column shows", async () => {
        const before = Array.from({ length: 5 }, (_, at) => started(at + 1, "building"));
        await showWith(waiting, { building: [...before, started(11, "building")], gate: board.gate });
        says(under(11));
      });
    });
  });
});

describe("Detailed sessions on the Labs page", () => {
  const SEQ = 7;
  const WHY = `A detailed sessions setting can be edited once the acting coordinator speaks protocol ${DETAILED_SESSIONS_SINCE}`;
  const coordinator = { id: "m2", name: "studio", listed: true, status: "online", acting: true, workspaces: [] } as unknown as MachineView;
  const fleet = (on: boolean | undefined, seq = SEQ, speaks = DETAILED_SESSIONS_SINCE) =>
    pageProps({
      here: "m1",
      machines: [coordinator],
      state: { ...emptyState, synced: true, protocols: { m2: speaks }, settings: { ...emptyState.settings, seq, ...(on !== undefined && { detailed_sessions: on }) } },
    });
  const section = () => screen.getByRole("region", { name: "On every machine" });
  const own = () => screen.getByRole("region", { name: "Detailed sessions" });
  const detailed = () => screen.getByRole<HTMLInputElement>("switch", { name: "Detailed sessions" });
  const answering = (status: number, body?: unknown) => {
    const fetched = vi.fn<typeof fetch>(async () => new Response(body === undefined ? null : JSON.stringify(body), { status, headers: { "content-type": "application/json" } }));
    vi.stubGlobal("fetch", fetched);
    return fetched;
  };
  const bodies = (fetched: ReturnType<typeof answering>) => fetched.mock.calls.map(([url, init]) => [url, init?.method, JSON.parse(String(init?.body))]);

  it("stands in its own section under the browser experiments and the line about this browser", async () => {
    await renderApp(<SettingsLabs {...fleet(undefined)} />, "/settings/labs");
    const line = screen.getByText("Your choice applies only to this browser. Other people and machines keep their own settings.");
    expect(line.compareDocumentPosition(section()) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(card().compareDocumentPosition(line) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(within(section()).getByRole("heading", { level: 3, name: "On every machine" })).toBeDefined();
    expect(within(own()).getByRole("heading", { level: 4, name: "Detailed sessions" })).toBeDefined();
    expect(within(own()).getByText("Show each command, its output and a summary of Claude’s thinking in session terminals, instead of folding them into one line.")).toBeDefined();
    expect(within(own()).getByText("Applies to every machine and to Claude sessions started from now on. Sessions already running don’t change.")).toBeDefined();
    expect(within(section()).queryByText("PREVIEW")).toBeNull();
    expect(within(section()).queryByRole("link")).toBeNull();
    expect(within(section()).queryByRole("button")).toBeNull();
  });

  it("shows the fleet's value and leaves the count to the browser experiments", async () => {
    await renderApp(<SettingsLabs {...fleet(undefined)} />, "/settings/labs");
    expect(detailed().checked).toBe(false);
    expect(within(own()).getByText("Off")).toBeDefined();
    cleanup();
    await renderApp(<SettingsLabs {...fleet(true)} />, "/settings/labs");
    expect(detailed().checked).toBe(true);
    expect(within(own()).getByText("On")).toBeDefined();
    expect(screen.getByText("0 of 2 enabled")).toBeDefined();
  });

  it("saves at once for the fleet and keeps nothing in the browser", async () => {
    const fetched = answering(204);
    await renderApp(<SettingsLabs {...fleet(false)} />, "/settings/labs");
    fireEvent.click(detailed());
    expect(detailed().checked).toBe(true);
    expect(within(own()).getByText("On")).toBeDefined();
    await waitFor(() => expect(bodies(fetched)).toEqual([["/api/labs/detailed-sessions", "POST", { on: true }]]));
    await act(() => new Promise((done) => setTimeout(done)));
    expect(detailed().checked).toBe(true);
    fireEvent.click(detailed());
    await waitFor(() => expect(bodies(fetched)).toEqual([expect.anything(), ["/api/labs/detailed-sessions", "POST", { on: false }]]));
    expect(detailed().checked).toBe(false);
    expect(localStorage.length).toBe(0);
    expect(sessionStorage.length).toBe(0);
  });

  it("keeps the focus and takes no second change while the first is being saved", async () => {
    let answer: (response: Response) => void = () => {};
    const fetched = vi.fn<typeof fetch>(() => new Promise((resolve) => (answer = resolve)));
    vi.stubGlobal("fetch", fetched);
    await renderApp(<SettingsLabs {...fleet(false)} />, "/settings/labs");
    detailed().focus();
    fireEvent.click(detailed());
    expect(detailed().checked).toBe(true);
    fireEvent.click(detailed());
    expect(fetched).toHaveBeenCalledTimes(1);
    expect(within(own()).getByText("On")).toBeDefined();
    expect(document.activeElement).toBe(detailed());
    expect(detailed().disabled).toBe(false);
    expect(detailed().getAttribute("aria-disabled")).toBe("true");
    await act(async () => answer(new Response(null, { status: 204 })));
    expect(detailed().getAttribute("aria-disabled")).toBeNull();
  });

  describe("when settings arrive while its save is on the way", () => {
    const pressedThen = async (...pushes: PageProps[]) => {
      let answer: (response: Response) => void = () => {};
      vi.stubGlobal("fetch", vi.fn<typeof fetch>(() => new Promise((resolve) => (answer = resolve))));
      const all = [fleet(false), ...pushes];
      const Driven = () => {
        const [at, setAt] = useState(0);
        return (
          <>
            <button onClick={() => setAt(at + 1)}>Settings arrive</button>
            <SettingsLabs {...all[at]!} />
          </>
        );
      };
      await renderApp(<Driven />, "/settings/labs");
      fireEvent.click(detailed());
      return {
        push: () => fireEvent.click(screen.getByRole("button", { name: "Settings arrive" })),
        saved: () => act(async () => answer(new Response(null, { status: 204 }))),
      };
    };

    it("stays as pressed after an unrelated change, until the fleet's next copy", async () => {
      const { push, saved } = await pressedThen(fleet(false, SEQ + 1), fleet(true, SEQ + 2), fleet(false, SEQ + 3));
      push();
      await saved();
      expect(detailed().checked).toBe(true);
      push();
      expect(detailed().checked).toBe(true);
      push();
      expect(detailed().checked).toBe(false);
    });

    it("follows another browser's later change when its own had already arrived", async () => {
      const { push, saved } = await pressedThen(fleet(true, SEQ + 1), fleet(false, SEQ + 2));
      push();
      push();
      await saved();
      expect(detailed().checked).toBe(false);
    });
  });

  it("follows a change made in another browser, also after a change of its own", async () => {
    answering(204);
    const shown = () => detailed().checked;
    const pushes: PageProps[] = [fleet(false), fleet(true, SEQ + 1), fleet(false, SEQ + 2), fleet(true, SEQ + 3)];
    const Driven = () => {
      const [at, setAt] = useState(0);
      return (
        <>
          <button onClick={() => setAt(at + 1)}>Settings arrive</button>
          <SettingsLabs {...pushes[at]!} />
        </>
      );
    };
    const push = () => fireEvent.click(screen.getByRole("button", { name: "Settings arrive" }));
    await renderApp(<Driven />, "/settings/labs");
    expect(shown()).toBe(false);
    push();
    expect(shown()).toBe(true);
    fireEvent.click(detailed());
    await waitFor(() => expect(shown()).toBe(false));
    push();
    expect(shown()).toBe(false);
    push();
    await waitFor(() => expect(shown()).toBe(true));
  });

  it("goes back to the fleet's value and says why when the save is refused", async () => {
    answering(503, { error: "no coordinator is online" });
    await renderApp(<SettingsLabs {...fleet(false)} />, "/settings/labs");
    fireEvent.click(detailed());
    expect((await within(own()).findByRole("alert")).textContent).toBe("no coordinator is online");
    expect(detailed().checked).toBe(false);
    expect(within(own()).getByText("Off")).toBeDefined();
    answering(204);
    fireEvent.click(detailed());
    await waitFor(() => expect(within(own()).queryByRole("alert")).toBeNull());
    expect(detailed().checked).toBe(true);
  });

  it("says detailed sessions was not saved when the refusal has no message", async () => {
    answering(503, { error: "" });
    await renderApp(<SettingsLabs {...fleet(false)} />, "/settings/labs");
    fireEvent.click(detailed());
    expect((await within(own()).findByRole("alert")).textContent).toBe("Detailed sessions was not saved.");
    expect(detailed().checked).toBe(false);
  });

  it("is locked with the reason while the acting coordinator is too old", async () => {
    await renderApp(<SettingsLabs {...fleet(false, SEQ, DETAILED_SESSIONS_SINCE - 1)} />, "/settings/labs");
    expect(detailed().disabled).toBe(true);
    expect(within(own()).getByText(WHY)).toBeDefined();
    cleanup();
    await renderApp(<SettingsLabs {...fleet(false)} />, "/settings/labs");
    expect(detailed().disabled).toBe(false);
    expect(within(own()).queryByText(WHY)).toBeNull();
  });

  it("lands on its switch from Jump to", async () => {
    await renderApp(<SettingsLabs {...fleet(false)} />, "/settings/labs#detailed-sessions");
    await waitFor(() => expect(document.activeElement).toBe(detailed()));
  });
});
