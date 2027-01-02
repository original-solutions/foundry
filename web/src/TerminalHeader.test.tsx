import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AnyRecord, Changes, FactoryStatus, HostSession, IssueKey, Shipping } from "./api";
import { changesQuery, GLANCE_EVERY } from "./changesRead";
import { emptyState, fleet, type FleetState, locate, withFactory } from "./fleet";
import type { Column, FlowBoard, FlowCard } from "./flow/place";
import { RECENT_KEY, recordViewed } from "./flow/recent";
import { FlowBoardContext } from "./flow/useFlowBoard";
import { Keyboards } from "./HostRunCard";
import { holdTerminalFocus, releaseTerminalFocus } from "./panes";
import { headerFit, TerminalHeader } from "./TerminalHeader";
import { factoryStatus, heldUp, ME, sample, session, settings, terminal, workspace } from "./test-fixtures";
import { json, renderApp, withBoard, withFleet } from "./test-utils";

const dirty: Changes = {
  base: "main",
  commits: [],
  files: [{ path: "README.md", from: null, status: "modified", added: 2, removed: 0, uncommitted: true, patch: null }],
};
const quiet: Shipping = { branch: "say-hi", pushed: false, unpushed: 0, pr: null, unreachable: false };

function located() {
  const machines = fleet(
    [sample(ME, 1), workspace(ME, "w1", "rate limit failed logins"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "idle"), terminal(ME, "t2", "w1")],
    settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }] }),
  );
  return locate(machines, "t1")!;
}

function layOut(width: number) {
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(private change: () => void) {}
      observe(element: Element) {
        element.getBoundingClientRect = () => ({ width }) as DOMRect;
        this.change();
      }
      disconnect() {}
    },
  );
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) => {
      if (url === "/api/machine") return json(200, { id: ME });
      if (url === "/api/workspaces/w1/changes") return json(200, dirty);
      if (url === "/api/workspaces/w1/pr") return json(200, quiet);
      throw new Error(`unexpected request ${url}`);
    }),
  );
}

async function header(width: number) {
  layOut(width);
  await renderApp(
    <TerminalHeader id="t1" located={located()} onJump={() => {}} onChanges={() => {}} onSteps={() => {}} onFind={() => {}} onSplit={() => {}} />,
  );
  const bar = await screen.findByRole("banner", { name: "Open terminal" });
  expect(within(bar).getByText("rate limit failed logins")).toBeTruthy();
  expect(within(bar).getByRole("tab", { selected: true }).textContent).toContain("opus");
  return bar;
}

afterEach(() => vi.unstubAllGlobals());

describe("headerFit", () => {
  it("gives the header's room out by how wide it is, and all of it while that is not known", () => {
    expect(headerFit(undefined)).toBe("wide");
    expect(headerFit(1400)).toBe("wide");
    expect(headerFit(900)).toBe("snug");
    expect(headerFit(608)).toBe("tight");
    expect(headerFit(358)).toBe("tight");
  });
});

describe("TerminalHeader", () => {
  it("has no Sessions button and no drawer button on a phone", async () => {
    const bar = await header(360);
    expect(within(bar).queryByRole("button", { name: "Sessions" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Sessions" })).toBeNull();
    expect(within(bar).queryByRole("button", { name: "Workspaces" })).toBeNull();
  });

  it("gives its phone buttons a finger-sized target on a touch screen", async () => {
    const bar = await header(360);
    for (const name of ["Jump to"]) {
      const target = within(bar).queryByRole("button", { name }) ?? screen.getByRole("button", { name });
      expect(target.className, name).toMatch(/(^| )pointer-coarse:(p-3|size-10)( |$)/);
    }
  });

  it("shows everything when wide: the machine, the next steps and the buttons' words", async () => {
    const bar = await header(1400);

    expect(within(bar).getByText("studio")).toBeTruthy();
    expect(await within(bar).findByRole("group", { name: "Next for opus" })).toBeTruthy();
    expect(within(bar).getByRole("button", { name: "Steps" }).textContent).toBe("Steps");
    expect(within(bar).getByRole("button", { name: /^Changes/ }).querySelector(".sr-only")).toBeNull();
  });

  it("when snug, gives up the next steps and the machine, and its buttons keep their names but not their words", async () => {
    const bar = await header(900);

    expect(within(bar).queryByRole("group", { name: "Next for opus" })).toBeNull();
    expect(within(bar).queryByText("studio")).toBeNull();
    expect(within(bar).getByRole("button", { name: "Steps" }).querySelector(".sr-only")).toBeTruthy();
    expect(within(bar).getByRole("button", { name: /^Changes/ }).querySelector(".sr-only")?.textContent).toBe("Changes");
    expect(within(bar).getByRole("tablist").className.split(" ")).not.toContain("order-last");
  });

  it("when tight, folds changes and steps into More and puts the tabs on their own row", async () => {
    const bar = await header(608);

    expect(within(bar).queryByRole("button", { name: /^Changes/ })).toBeNull();
    expect(within(bar).queryByRole("button", { name: "Steps" })).toBeNull();
    expect(within(bar).getByRole("button", { name: "Find" })).toBeTruthy();
    expect(within(bar).getByRole("tablist").className.split(" ")).toContain("order-last");
  });

  it("keeps the opened changes' size fresh, and stops reading them once the daemon answers 404", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      layOut(1400);
      let answer = () => json(200, dirty);
      let reads = 0;
      vi.stubGlobal(
        "fetch",
        vi.fn(async (url: string) => {
          if (url === "/api/machine") return json(200, { id: ME });
          if (url === "/api/workspaces/w1/pr") return json(200, quiet);
          if (url !== "/api/workspaces/w1/changes") throw new Error(`unexpected request ${url}`);
          reads += 1;
          return answer();
        }),
      );
      const { client } = await renderApp(
        <TerminalHeader id="t1" located={located()} onJump={() => {}} onChanges={() => {}} onSteps={() => {}} onFind={() => {}} />,
      );
      act(() => client.setQueryData(changesQuery("w1").queryKey, dirty));
      const changes = await screen.findByRole("button", { name: /^Changes/ });
      await waitFor(() => expect(changes.textContent).toContain("+2"));
      await waitFor(() => expect(reads).toBe(1));
      await act(() => vi.advanceTimersByTimeAsync(GLANCE_EVERY + 100));
      expect(reads).toBe(2);
      answer = () => json(404, { error: "workspace w1 is not a live workspace of this machine" });
      await act(() => vi.advanceTimersByTimeAsync(GLANCE_EVERY));
      expect(reads).toBe(3);
      await act(() => vi.advanceTimersByTimeAsync(GLANCE_EVERY * 5));
      expect(reads).toBe(3);
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("place", () => {
  const run = { run: "o__r__162__1", issue: 162, url: "https://github.com/o/r/issues/162" };

  async function placed(width: number, factory?: { run: string; issue: IssueKey; url?: string }, split = false) {
    layOut(width);
    const at = located();
    const where = factory ? { ...at, workspace: { ...at.workspace, factory } } : at;
    await renderApp(<TerminalHeader id="t1" located={where} onJump={() => {}} onChanges={() => {}} onClosePane={split ? () => {} : undefined} />);
    return await screen.findByRole("banner", { name: "Open terminal" });
  }

  it("names the project, then a slash, then the workspace, at every fit", async () => {
    for (const width of [1400, 900, 608]) {
      const bar = await placed(width);
      const project = within(bar).getByText("demo");
      expect(project.getAttribute("title")).toBe("demo");
      expect(project.className.split(" ")).toEqual(expect.arrayContaining(["shrink-0", "max-w-[16ch]", "truncate"]));
      expect(project.className).not.toMatch(/hidden/);
      const slash = project.nextElementSibling as HTMLElement;
      expect(slash.textContent).toBe("/");
      expect(slash.getAttribute("aria-hidden")).toBe("true");
      expect(slash.className.split(" ")).toContain("text-neutral-600");
      const name = slash.nextElementSibling as HTMLElement;
      expect(name.textContent).toBe("rate limit failed logins");
      expect(name.className.split(" ")).toContain("truncate");
      expect(project.parentElement?.className.split(" ")).not.toContain("md:max-w-64");
      cleanup();
    }
  });

  it("caps the identity block wider when the header has one row", async () => {
    const bar = await placed(1400);
    expect(within(bar).getByText("demo").parentElement?.className.split(" ")).toContain("md:max-w-96");
  });

  it("names the project in a split pane too", async () => {
    const bar = await placed(1400, undefined, true);
    expect(within(bar).getByText("demo")).toBeTruthy();
  });

  it("links the factory issue after the identity block, at every fit", async () => {
    for (const width of [1400, 900, 608]) {
      const bar = await placed(width, run);
      const link = within(bar).getByRole("link", { name: "Issue #162" });
      expect(link.textContent).toBe("#162");
      expect(link.getAttribute("href")).toBe("https://github.com/o/r/issues/162");
      expect(link.getAttribute("target")).toBe("_blank");
      expect(link.getAttribute("rel")).toBe("noreferrer");
      expect(link.className.split(" ")).toEqual(expect.arrayContaining(["text-sky-300", "hover:underline", "shrink-0", "text-xs"]));
      expect(link.previousElementSibling?.contains(within(bar).getByText("demo"))).toBe(true);
      cleanup();
    }
  });

  it("names an issue with a prefix without a link", async () => {
    const bar = await placed(1400, { run: "o__r__ISS-162__1", issue: "ISS-162" });
    expect(within(bar).getByText("ISS-162").tagName).toBe("SPAN");
    expect(within(bar).queryByRole("link", { name: /ISS-162/ })).toBeNull();
  });

  it("draws no issue link for a workspace with no factory issue", async () => {
    const bar = await placed(1400);
    expect(within(bar).queryByRole("link", { name: /^Issue/ })).toBeNull();
    expect(within(bar).queryByText(/^#/)).toBeNull();
  });

  it("shows the pull request chip after the issue link", async () => {
    const bar = await placed(1400, run);
    const chip = await within(bar).findByText("No PR");
    const issue = within(bar).getByRole("link", { name: "Issue #162" });
    expect(issue.compareDocumentPosition(chip) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(chip.compareDocumentPosition(within(bar).getByRole("tablist")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });
});

describe("TerminalHeader closing a pane", () => {
  it("gives the keyboard back to the open terminal once Close pane has gone with its side", async () => {
    layOut(1400);
    const focus = vi.fn();
    holdTerminalFocus(focus);
    function Split() {
      const [split, setSplit] = useState(true);
      return <TerminalHeader id="t1" located={located()} onJump={() => {}} onChanges={() => {}} onClosePane={split ? () => setSplit(false) : undefined} />;
    }
    try {
      await renderApp(<Split />);
      const close = await screen.findByRole("button", { name: "Close pane" });
      close.focus();
      fireEvent.click(close);
      await waitFor(() => expect(screen.queryByRole("button", { name: "Close pane" })).toBeNull());
      await waitFor(() => expect(focus).toHaveBeenCalled());
    } finally {
      releaseTerminalFocus(focus);
    }
  });
});

describe("Take over and Hand back", () => {
  const relay = (over: Partial<HostSession> = {}): HostSession => ({
    session: "r1",
    generation: 1,
    owner: ME,
    workspace: "w9",
    project: "p1",
    task: { kind: "factory", run: "o__r__162__1" },
    state: "working",
    offset: 0,
    prompts: 1,
    steps: { launch: 1, capture: 0, kill: 0, wake: 0 },
    keyboard: { holder: "factory" },
    power: "running",
    ...over,
  });
  const status = (over: { step?: string; gating?: boolean } = {}) =>
    ({
      "o/r": { runs: [{ run: "o__r__162__1", title: "t", step: "building", machine: ME, gate_retries_used: 0, minutes_used: 1, workspaces: [], sessions: [], holds_slot: true, holds_gate: false, relaunching: false, ...over }], held_up: [] },
    }) as unknown as Record<string, FactoryStatus>;

  let posts: string[] = [];
  let refuse: string | undefined;

  async function relayed(sessions: HostSession[], factory: Record<string, FactoryStatus>) {
    posts = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init?: RequestInit) => {
        if (init?.method === "POST") {
          posts.push(url);
          return refuse ? json(409, { error: refuse }) : new Response(null, { status: 204 });
        }
        if (url === "/api/machine") return json(200, { id: ME });
        throw new Error(`unexpected request ${url}`);
      }),
    );
    const machines = fleet([sample(ME, 1)], settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }] }));
    await renderApp(
      <Keyboards.Provider value={{ sessions, factory }}>
        <TerminalHeader id="r1" located={locate(machines, "r1", sessions, [])!} onJump={() => {}} onChanges={() => {}} />
      </Keyboards.Provider>,
    );
    return await screen.findByRole("banner", { name: "Open terminal" });
  }

  it("offers Take over on a relay factory session whose run is building", async () => {
    const bar = await relayed([relay()], status());
    expect(within(bar).queryByRole("button", { name: "Take over" })).not.toBeNull();
    expect(within(bar).queryByRole("button", { name: "Hand back" })).toBeNull();
  });

  it("does not offer Take over while the run's build is at rest for its gate", async () => {
    const bar = await relayed([relay()], status({ gating: true }));
    expect(within(bar).queryByRole("button", { name: "Take over" })).toBeNull();
  });

  it("does not offer Take over while the run is at its review step", async () => {
    const bar = await relayed([relay()], status({ step: "review" }));
    expect(within(bar).queryByRole("button", { name: "Take over" })).toBeNull();
  });

  it("offers Hand back while the person holds the keyboard", async () => {
    const bar = await relayed([relay({ keyboard: { holder: "person" } })], status());
    expect(within(bar).queryByRole("button", { name: "Hand back" })).not.toBeNull();
    expect(within(bar).queryByRole("button", { name: "Take over" })).toBeNull();
  });

  it("offers neither on a manual relay session", async () => {
    const bar = await relayed([relay({ task: { kind: "manual" } })], status());
    expect(within(bar).queryByRole("button", { name: "Take over" })).toBeNull();
    expect(within(bar).queryByRole("button", { name: "Hand back" })).toBeNull();
  });

  it("offers neither on a finished or failed session", async () => {
    for (const state of ["finished", "failed"] as const) {
      for (const holder of ["factory", "person"] as const) {
        const bar = await relayed([relay({ state, keyboard: { holder } })], status());
        expect(within(bar).queryByRole("button", { name: "Take over" })).toBeNull();
        expect(within(bar).queryByRole("button", { name: "Hand back" })).toBeNull();
        cleanup();
      }
    }
  });

  it("offers neither while the keyboard is being handed back", async () => {
    const bar = await relayed([relay({ keyboard: { holder: "handing_back", target: 3 } })], status());
    expect(within(bar).queryByRole("button", { name: "Take over" })).toBeNull();
    expect(within(bar).queryByRole("button", { name: "Hand back" })).toBeNull();
  });

  it("posts Take over and Hand back to the session", async () => {
    refuse = undefined;
    let bar = await relayed([relay()], status());
    fireEvent.click(within(bar).getByRole("button", { name: "Take over" }));
    await waitFor(() => expect(posts).toEqual(["/api/sessions/r1/take-over"]));
    cleanup();
    bar = await relayed([relay({ keyboard: { holder: "person" } })], status());
    fireEvent.click(within(bar).getByRole("button", { name: "Hand back" }));
    await waitFor(() => expect(posts).toEqual(["/api/sessions/r1/hand-back"]));
  });

  it("shows the refusal when the server answers 409", async () => {
    refuse = "a send is unsettled";
    let bar = await relayed([relay()], status());
    fireEvent.click(within(bar).getByRole("button", { name: "Take over" }));
    expect((await within(bar).findByRole("alert")).textContent).toBe("Could not take over: a send is unsettled.");
    cleanup();
    refuse = "not yours";
    bar = await relayed([relay({ keyboard: { holder: "person" } })], status());
    fireEvent.click(within(bar).getByRole("button", { name: "Hand back" }));
    expect((await within(bar).findByRole("alert")).textContent).toBe("Could not hand back: not yours.");
    refuse = undefined;
  });
});

describe("the open terminal's stage on Flow", () => {
  beforeEach(() => localStorage.clear());

  const card = (key: string, column: Column, extra: Partial<FlowCard> = {}): FlowCard => ({
    key,
    kind: "run",
    column,
    project: "p1",
    issue: 7,
    title: "Fix the login",
    workspaces: [],
    terminals: [{ kind: "shell", terminal: "t1", state: "running", exitCode: null, workspace: "w1" }],
    items: [],
    feedbackWaiting: false,
    dead: false,
    waitsForGateSlot: false,
    blocked: false,
    ...extra,
  });
  const other = card("o__r__9__1", "gate", { issue: 9, title: "Another job", terminals: [] });

  const boardOf = (...cards: FlowCard[]): FlowBoard => {
    const columns: FlowBoard["columns"] = { need: [], next: [], building: [], gate: [], merge: [] };
    for (const one of cards) columns[one.column].push(one);
    return { columns, offBoard: [] };
  };

  async function on(first: FlowBoard | undefined, { width = 1400, beside: apart = false } = {}) {
    layOut(width);
    let put: (board: FlowBoard | undefined) => void = () => {};
    let focus: (beside: boolean) => void = () => {};
    function Page() {
      const [board, setBoard] = useState(first);
      const [beside, setBeside] = useState(apart);
      put = setBoard;
      focus = (next) => setBeside(next);
      return (
        <FlowBoardContext.Provider value={board}>
          <TerminalHeader id="t1" located={located()} onJump={() => {}} onChanges={() => {}} beside={beside} />
        </FlowBoardContext.Provider>
      );
    }
    const { router } = await renderApp(<Page />, "/terminals/t1");
    return { router, put: (board: FlowBoard | undefined) => act(() => put(board)), focus: (beside: boolean) => act(() => focus(beside)) };
  }

  const pill = () => screen.queryByTitle("Show this card on Flow");
  const kept = () => (JSON.parse(localStorage.getItem(RECENT_KEY) ?? "[]") as { id: string; viewedColumn: Column }[]).map(({ id, viewedColumn }) => `${id} ${viewedColumn}`);

  it.each([
    ["there is no board", undefined],
    ["no card holds the terminal", boardOf(other)],
  ])("shows no stage and records nothing when %s", async (_, board) => {
    await on(board);
    expect(await screen.findByRole("banner", { name: "Open terminal" })).toBeTruthy();
    expect(pill()).toBeNull();
    expect(kept()).toEqual([]);
  });

  it("links the card's live stage back to the card on Flow, and follows the card as it moves", async () => {
    const { router, put } = await on(boardOf(card("o__r__7__1", "building")));
    expect(pill()?.textContent).toBe("Building");
    expect(pill()?.querySelector("[data-stage-dot]")?.className).toContain("bg-(--flow-accent)");
    expect(pill()?.getAttribute("href")).toBe("/?card=o__r__7__1");

    put(boardOf(card("o__r__7__2", "gate")));
    expect(pill()?.textContent).toBe("Gate");
    expect(pill()?.querySelector("[data-stage-dot]")?.className).toContain("bg-(--flow-warn)");
    expect(pill()?.getAttribute("href")).toBe("/?card=o__r__7__2");

    fireEvent.click(pill()!);
    await waitFor(() => expect(router.state.location.pathname).toBe("/"));
    expect(router.state.location.search).toMatchObject({ card: "o__r__7__2" });
    expect(router.state.location.state).toMatchObject({ focusCard: true });
  });

  it("reads Building while a session a person started works in a stuck run's workspace, and Need you once it is idle", async () => {
    layOut(1400);
    const RUN = "o__r__12__1";
    const SETTINGS = settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }] });
    const said = { p1: { ...factoryStatus("p1", {}).p1, held_up: [heldUp({ run: RUN, kind: "stuck", workspaces: ["w1"] })] } };
    const records = (state: "working" | "idle", version: number): AnyRecord[] => [sample(ME, 1), workspace(ME, "w1", "fac/12-1"), terminal(ME, "t2", "w1"), session(ME, "s2", "w1", "t2", state, { version })];
    let put: (next: AnyRecord[]) => void = () => {};
    function Page() {
      const [now, setNow] = useState(records("working", 9));
      useEffect(() => {
        put = setNow;
      }, []);
      const machines = withFactory(fleet(now, SETTINGS, {}, [ME]), said);
      const state: FleetState = { ...emptyState, synced: true, settings: SETTINGS, factory: said, records: now };
      return withFleet(withBoard(<TerminalHeader id="t2" located={locate(machines, "t2")!} onJump={() => {}} onChanges={() => {}} />), { state, sent: state, here: ME, machines });
    }
    await renderApp(<Page />, "/terminals/t2");
    await waitFor(() => expect(pill()?.textContent).toBe("Building"));
    act(() => put(records("idle", 10)));
    expect(pill()?.textContent).toBe("Need you");
  });

  it("finds the card by the terminal's workspace when the card lists no terminal", async () => {
    await on(boardOf(card("o__r__7__1", "merge", { terminals: [{ kind: "shell", terminal: "t9", state: "running", exitCode: null, workspace: "w1" }] })));
    expect(pill()?.textContent).toBe("Ready for merge");
  });

  it("puts the card first when the terminal opens, once, and keeps the stage it had then", async () => {
    recordViewed(other, other.title);
    const { put } = await on(boardOf(card("o__r__7__1", "building"), other));
    expect(kept()).toEqual(["p1#7 building", "p1#9 gate"]);

    act(() => recordViewed(other, other.title));
    put(boardOf(card("o__r__7__1", "gate"), other));
    put(undefined);
    put(boardOf(card("o__r__7__1", "gate"), other));
    expect(kept()).toEqual(["p1#9 gate", "p1#7 building"]);
  });

  it("records the card once the board has it", async () => {
    const { put } = await on(boardOf());
    expect(kept()).toEqual([]);
    put(boardOf(card("o__r__7__1", "building")));
    expect(kept()).toEqual(["p1#7 building"]);
  });

  it("records the pane beside only when it becomes the open one, each time it does", async () => {
    const { focus } = await on(boardOf(card("o__r__7__1", "building"), other), { beside: true });
    expect(pill()?.textContent).toBe("Building");
    expect(kept()).toEqual([]);
    focus(false);
    expect(kept()).toEqual(["p1#7 building"]);
    focus(true);
    act(() => recordViewed(other, other.title));
    focus(false);
    expect(kept()).toEqual(["p1#7 building", "p1#9 gate"]);
  });

  it("keeps the stage's name but not its word on a narrow header, with a finger-sized target", async () => {
    await on(boardOf(card("o__r__7__1", "building")), { width: 360 });
    expect(screen.getByRole("link", { name: "Building" })).toBe(pill());
    expect(pill()?.querySelector(".sr-only")?.textContent).toBe("Building");
    expect(pill()?.className).toMatch(/(^| )pointer-coarse:size-10( |$)/);
  });

  it("keeps the stage's word on a header with room", async () => {
    await on(boardOf(card("o__r__7__1", "building")), { width: 900 });
    expect(pill()?.querySelector(".sr-only")).toBeNull();
  });
});
