import { focusManager, onlineManager } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Mark } from "./api";
import { GLANCE_EVERY } from "./changesRead";
import { buttonShape, pressed } from "./Modal";
import { holdTerminalFocus, releaseTerminalFocus } from "./panes";
import { RETRY_EVERY } from "./poll";
import { StepRow, StepsPanel, type StepsOf } from "./StepsPanel";
import { json, mockFetch, renderApp } from "./test-utils";
import { STEPS_EVERY, trailQuery } from "./trailRead";

afterEach(() => vi.unstubAllGlobals());

const at = Date.now() - 60_000;
const trail: Mark[] = [
  { kind: "prompt", text: "fix the login bug", at },
  { kind: "tool", tool: "Read", text: "Read src/login.ts", at: at + 1000 },
  { kind: "tool", tool: "Bash", text: "$ npm test", at: at + 2000 },
  { kind: "done", text: "", at: at + 41_000 },
  { kind: "prompt", text: "now add a test", at: at + 50_000 },
  { kind: "tool", tool: "Edit", text: "Edit src/login.test.ts", at: at + 51_000 },
  { kind: "ask", text: "Claude needs your permission to use Bash", at: at + 52_000 },
];

const session: StepsOf = { kind: "session", id: "s1", name: "opus", glyph: "waiting", label: "Needs you" };

async function opened(of: StepsOf, ...answers: Response[]) {
  const onClose = vi.fn();
  const calls = mockFetch(...answers);
  await renderApp(<StepsPanel of={of} onClose={onClose} />);
  return { calls, onClose, panel: screen.getByRole("complementary", { name: "Steps" }) };
}

describe("StepsPanel", () => {
  it("reads the session's trail and shows its newest turn step by step", async () => {
    const { calls, panel } = await opened(session, json(200, { steps: trail }));
    const turn = await within(panel).findByRole("listitem", { name: /now add a test/ });
    expect(calls[0]).toEqual({ url: "/api/sessions/s1/trail", method: "POST", body: undefined });
    const steps = within(turn).getAllByRole("listitem").map((li) => li.textContent);
    expect(steps[0]).toContain("Edit src/login.test.ts");
    expect(steps[1]).toContain("Claude needs your permission to use Bash");
    expect(turn.textContent).toContain("Needs you");
    expect(steps[0]).toMatch(/(now|\d+[smhd] ago)$/);
  });

  it("folds an earlier turn to its prompt, what it did and how long it took, and opens it on a click", async () => {
    const { panel } = await opened(session, json(200, { steps: trail }));
    const earlier = await within(panel).findByRole("listitem", { name: /fix the login bug/ });
    expect(earlier.textContent).toContain("1 read · 1 command");
    expect(earlier.textContent).toContain("41s");
    expect(within(earlier).queryByText("npm test")).toBeNull();
    fireEvent.click(within(earlier).getByRole("button", { expanded: false }));
    expect(within(earlier).getByText("npm test")).toBeTruthy();
    expect(earlier.textContent).toMatch(/finished in 41s/i);
  });

  it("says when a session has taken no steps yet", async () => {
    const { panel } = await opened({ ...session, glyph: "ready", label: "Ready" }, json(200, { steps: [] }));
    await waitFor(() => expect(panel.textContent).toMatch(/no steps yet/i));
  });

  it("says a session's steps are gone when its machine answers 404, instead of showing an error code", async () => {
    const { panel } = await opened(session, json(404, { error: "no session here" }));
    await waitFor(() => expect(panel.textContent).toMatch(/steps are gone: it ended, or its machine's daemon restarted/i));
    expect(panel.textContent).not.toMatch(/another machine|not this one|no session here/i);
  });

  it("says the session's machine runs an older Foundry when it answers 400, instead of its refusal", async () => {
    const { panel } = await opened(session, json(400, { error: "unknown route" }));
    await waitFor(() => expect(panel.textContent).toMatch(/machine that runs this session runs an older Foundry/i));
    expect(panel.textContent).not.toContain("unknown route");
  });

  it("asks nothing for a shell, which has no hooks", async () => {
    const { calls, panel } = await opened({ kind: "shell", name: "shell" });
    expect(panel.textContent).toMatch(/shell has no hooks/i);
    expect(calls).toEqual([]);
  });

  it("closes from its button, and gives the keyboard back to the open terminal", async () => {
    const focus = vi.fn();
    holdTerminalFocus(focus);
    try {
      const { onClose, panel } = await opened(session, json(200, { steps: [] }));
      const close = within(panel).getByRole("button", { name: "Close steps" });
      close.focus();
      fireEvent.click(close);
      expect(onClose).toHaveBeenCalled();
      cleanup();
      await waitFor(() => expect(focus).toHaveBeenCalled());
    } finally {
      releaseTerminalFocus(focus);
    }
  });
});

describe("StepsPanel on what failed and what the agent said", () => {
  const ended = { ...session, glyph: "done", label: "Done" } as StepsOf;
  const bash = (text: string, more: Partial<Mark> = {}): Mark => ({ kind: "tool", tool: "Bash", text, at: at + 1000, ...more });
  const turn = (...rest: Mark[]): Mark[] => [{ kind: "prompt", text: "run the checks", at }, ...rest];
  const done = (more: Partial<Mark> = {}): Mark => ({ kind: "done", text: "", at: at + 240_000, ...more });
  const row = (panel: HTMLElement, text: RegExp) => within(panel).getAllByRole("listitem").filter((li) => text.test(li.textContent ?? "")).at(-1)!;

  const tall = (height: number) => vi.spyOn(HTMLElement.prototype, "scrollHeight", "get").mockReturnValue(height);
  const fits = (height: number) => vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(height);
  afterEach(() => vi.restoreAllMocks());

  it("marks a failed command with its exit code and the end of its error, and leaves the one that passed as it was", async () => {
    const { panel } = await opened(ended, json(200, { steps: turn(bash("$ npm run lint"), bash("$ npm test", { outcome: "failed", code: 1, error: "first line\n1 failing" }), done()) }));
    await within(panel).findByText("npm test");
    const failed = row(panel, /npm test/);
    expect(within(failed).getByText("Exit 1")).toBeTruthy();
    expect(within(failed).getByText("npm test").className).toContain("text-red-300");
    const error = within(failed).getByText(/1 failing/);
    expect(error.textContent).toBe("first line\n1 failing");
    expect(error.className).toMatch(/whitespace-pre-wrap/);
    expect(error.className).toMatch(/overflow-y-auto/);
    const passed = row(panel, /npm run lint/);
    expect(passed.textContent).toMatch(/^\$npm run lint(now|\d+[smhd] ago)$/);
    expect(passed.innerHTML).not.toContain("text-red-");
    expect(panel.textContent).toContain("2 commands · 1 failed");
  });

  it("starts the end of an error at its last line, and lets the keyboard scroll it", async () => {
    tall(500);
    const { panel } = await opened(ended, json(200, { steps: turn(bash("$ npm test", { outcome: "failed", code: 1, error: "a\nb\nlast" }), done()) }));
    const error = await within(panel).findByLabelText("The end of the error");
    expect(error.scrollTop).toBe(500);
    expect(error.tabIndex).toBe(0);
  });

  it("leaves the error's text out of a row that is shown outside the panel", () => {
    render(<StepRow step={bash("$ npm test", { outcome: "failed", code: 1, error: "1 failing" })} now={at + 2000} />);
    expect(screen.getByText("Exit 1")).toBeTruthy();
    expect(screen.queryByText("1 failing")).toBeNull();
  });

  it("says Failed for a step that failed without a code", async () => {
    const { panel } = await opened(ended, json(200, { steps: turn({ kind: "tool", tool: "Edit", text: "Edit a.ts", at, outcome: "failed" }, done()) }));
    await within(panel).findByText("Edit a.ts");
    expect(within(row(panel, /Edit a.ts/)).getByText("Failed")).toBeTruthy();
  });

  it("says Exit 0 for a failure whose code is 0", async () => {
    const { panel } = await opened(ended, json(200, { steps: turn(bash("$ odd", { outcome: "failed", code: 0 }), done()) }));
    expect(await within(panel).findByText("Exit 0")).toBeTruthy();
  });

  it("says Stopped in the ordinary colour, and does not count it as failed", async () => {
    const { panel } = await opened(ended, json(200, { steps: turn(bash("$ sleep 600", { outcome: "stopped" }), done()) }));
    await within(panel).findByText("sleep 600");
    const stopped = row(panel, /sleep 600/);
    expect(within(stopped).getByText("Stopped")).toBeTruthy();
    expect(stopped.innerHTML).not.toContain("text-red-");
    expect(panel.textContent).toContain("1 command");
    expect(panel.textContent).not.toMatch(/failed/i);
  });

  it("shows what the agent said before how long the turn took, as plain text with its lines kept", async () => {
    const { panel } = await opened(ended, json(200, { steps: turn(bash("$ ls"), done({ said: "**Done.**\n<b>two</b>" })) }));
    const said = await within(panel).findByText(/Done\./);
    expect(said.textContent).toBe("**Done.**\n<b>two</b>");
    expect(said.className).toMatch(/whitespace-pre-wrap/);
    expect(panel.textContent).toMatch(/two<\/b>.*Finished in 4m/s);
    expect(within(panel).queryByRole("button", { name: "Show all" })).toBeNull();
  });

  it("holds a long message at 12 lines until Show all, which reads nothing more", async () => {
    tall(600);
    fits(240);
    const long = Array.from({ length: 30 }, (_, i) => `line ${i + 1}`).join("\n");
    const { calls, panel } = await opened(ended, json(200, { steps: turn(done({ said: long })) }));
    const said = await within(panel).findByText(/line 30/);
    expect(said.className).toContain("line-clamp-12");
    const before = calls.length;
    fireEvent.click(within(panel).getByRole("button", { name: "Show all" }));
    expect(said.className).not.toContain("line-clamp");
    expect(said.textContent).toBe(long);
    expect(within(panel).queryByRole("button", { name: "Show all" })).toBeNull();
    expect(document.activeElement).toBe(said);
    expect(calls.length).toBe(before);
  });

  it("says the model request failed in place of how long the turn took", async () => {
    const { panel } = await opened(ended, json(200, { steps: turn(bash("$ ls"), done({ outcome: "failed", said: "API Error: 529" })) }));
    expect(await within(panel).findByText("The model request failed")).toBeTruthy();
    expect(panel.textContent).toContain("API Error: 529");
    expect(panel.textContent).not.toContain("Finished in");
    expect(panel.textContent).not.toContain("1 failed");
  });

  it("says only the newest 200 steps are kept once it has 200, and not before", async () => {
    const many = (n: number) => Array.from({ length: n }, (_, i) => bash(`$ echo ${i}`));
    const { panel } = await opened(ended, json(200, { steps: many(200) }));
    expect(await within(panel).findByText("Only the newest 200 steps are kept.")).toBeTruthy();
    cleanup();
    const fewer = await opened(ended, json(200, { steps: many(199) }));
    await within(fewer.panel).findByText("echo 198");
    expect(within(fewer.panel).queryByText("Only the newest 200 steps are kept.")).toBeNull();
  });

  it("shows the words of a 503 when the secret store cannot be read", async () => {
    const words = "the secret store could not be read, so the answer, which must have the known secrets hidden, is not shown";
    const { panel } = await opened(ended, json(503, { error: words }));
    expect(await within(panel).findByText(words)).toBeTruthy();
  });
});

describe("StepsPanel by file", () => {
  afterEach(() => localStorage.clear());

  const changes = {
    base: "main",
    commits: [],
    files: [{ path: "src/login.test.ts", from: null, status: "added", added: 12, removed: 0, uncommitted: true, patch: "" }],
  };
  const inWorkspace: StepsOf = { ...session, workspace: "w1" };

  async function byFile(onFile = vi.fn()) {
    const calls = mockFetch(json(200, { steps: trail }), json(200, changes));
    await renderApp(<StepsPanel of={inWorkspace} onClose={() => {}} onFile={onFile} />);
    const panel = screen.getByRole("complementary", { name: "Steps" });
    fireEvent.click(within(panel).getByRole("button", { name: "Files" }));
    return { calls, panel, onFile };
  }

  it("turns the trail into the files the session touched, with what it did to each, and the commands it ran", async () => {
    const { calls, panel } = await byFile();
    const files = await within(panel).findByRole("list", { name: "Files" });
    const rows = within(files).getAllByRole("listitem").map((li) => li.textContent);
    expect(rows[0]).toContain("login.test.ts");
    expect(rows[0]).toContain("1 edit");
    expect(rows[1]).toContain("login.ts");
    expect(rows[1]).toContain("1 read");
    const commands = within(panel).getByRole("list", { name: "Commands" });
    expect(commands.textContent).toContain("npm test");
    expect(within(panel).queryByText(/needs your permission/)).toBeNull();
    await waitFor(() => expect(calls.map((c) => c.url)).toContain("/api/workspaces/w1/changes"));
  });

  it("reads the workspace's changes again every GLANCE_EVERY while Files is open, with no header beside it", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      let reads = 0;
      vi.stubGlobal(
        "fetch",
        vi.fn(async (url: string) => {
          if (url.endsWith("/changes")) {
            reads += 1;
            return json(200, changes);
          }
          return json(200, { steps: trail });
        }),
      );
      await renderApp(<StepsPanel of={inWorkspace} onClose={() => {}} />);
      fireEvent.click(screen.getByRole("button", { name: "Files" }));
      await waitFor(() => expect(reads).toBe(1));
      await act(() => vi.advanceTimersByTimeAsync(GLANCE_EVERY + 100));
      expect(reads).toBe(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it("shows a changed file's lines from the workspace's changes, and opens its diff", async () => {
    const { panel, onFile } = await byFile();
    const open = await within(panel).findByRole("button", { name: /src\/login\.test\.ts/ });
    expect(open.textContent).toContain("+12");
    fireEvent.click(open);
    expect(onFile).toHaveBeenCalledWith("src/login.test.ts");
    expect(within(panel).queryByRole("button", { name: /src\/login\.ts/ })).toBeNull();
  });

  it("says when an edited file holds no change any more, and offers no diff for it", async () => {
    mockFetch(json(200, { steps: trail }), json(200, { ...changes, files: [] }));
    await renderApp(<StepsPanel of={inWorkspace} onClose={() => {}} onFile={() => {}} />);
    fireEvent.click(screen.getByRole("button", { name: "Files" }));
    const files = await screen.findByRole("list", { name: "Files" });
    await waitFor(() => expect(within(files).getAllByRole("listitem")[0].textContent).toContain("no change now"));
    expect(within(files).queryByRole("button")).toBeNull();
  });

  it("keeps the choice of turns or files for the next session", async () => {
    await byFile();
    expect(screen.getByRole("button", { name: "Files" }).getAttribute("aria-pressed")).toBe("true");
    for (const name of ["Turns", "Files"]) {
      expect(`${buttonShape} ${pressed}`.split(" ").filter((c) => !screen.getByRole("button", { name }).classList.contains(c))).toEqual([]);
    }
    cleanup();
    mockFetch(json(200, { steps: trail }), json(200, changes));
    await renderApp(<StepsPanel of={inWorkspace} onClose={() => {}} />);
    expect(await screen.findByRole("list", { name: "Files" })).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Turns" }));
    expect(await screen.findByRole("listitem", { name: /now add a test/ })).toBeDefined();
  });

  it("opens an edit's diff from its step in a turn", async () => {
    const onFile = vi.fn();
    mockFetch(json(200, { steps: trail }));
    await renderApp(<StepsPanel of={inWorkspace} onClose={() => {}} onFile={onFile} />);
    fireEvent.click(await screen.findByRole("button", { name: /Edit src\/login\.test\.ts/ }));
    expect(onFile).toHaveBeenCalledWith("src/login.test.ts");
    fireEvent.click(within(screen.getByRole("listitem", { name: /fix the login bug/ })).getByRole("button", { expanded: false }));
    expect(screen.queryByRole("button", { name: /Read src\/login\.ts/ })).toBeNull();
  });

  it("offers no files for a shell", async () => {
    await opened({ kind: "shell", name: "shell" });
    expect(screen.queryByRole("button", { name: "Files" })).toBeNull();
  });
});

describe("StepsPanel reading again", () => {
  let answer: () => Response;
  let reads = 0;

  function Moving({ first, then }: { first: StepsOf; then: StepsOf }) {
    const [of, setOf] = useState(first);
    return (
      <>
        <button type="button" onClick={() => setOf(then)}>
          change state
        </button>
        <StepsPanel of={of} onClose={() => {}} />
      </>
    );
  }

  async function watch(first: StepsOf, then: StepsOf = first) {
    reads = 0;
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => {
        reads += 1;
        return answer();
      }),
    );
    const view = await renderApp(<Moving first={first} then={then} />);
    await waitFor(() => expect(reads).toBe(1));
    return view;
  }

  const wait = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
  const working: StepsOf = { ...session, glyph: "working", label: "Working" };

  afterEach(() => vi.useRealTimers());

  it("reads a working session's trail every STEPS_EVERY", async () => {
    answer = () => json(200, { steps: trail });
    await watch(working);
    await wait(5 * STEPS_EVERY + 100);
    expect(reads).toBe(6);
  });

  it("stays at the bottom when the newest step gains its error", async () => {
    const height = vi.spyOn(HTMLElement.prototype, "scrollHeight", "get").mockReturnValue(500);
    try {
      const command: Mark = { kind: "tool", tool: "Bash", text: "$ npm test", at };
      answer = () => json(200, { steps: [command] });
      await watch(working);
      const scroller = (await screen.findByText("npm test")).closest(".overflow-y-auto")!;
      expect(scroller.scrollTop).toBe(500);
      height.mockReturnValue(600);
      answer = () => json(200, { steps: [{ ...command, outcome: "failed", code: 1, error: "1 failing" }] });
      await wait(STEPS_EVERY + 100);
      await screen.findByText("1 failing");
      expect(scroller.scrollTop).toBe(600);
    } finally {
      height.mockRestore();
    }
  });

  it("leaves a reader who scrolled up where they are when the newest step gains its error", async () => {
    const height = vi.spyOn(HTMLElement.prototype, "scrollHeight", "get").mockReturnValue(500);
    try {
      const command: Mark = { kind: "tool", tool: "Bash", text: "$ npm test", at };
      answer = () => json(200, { steps: [command] });
      await watch(working);
      const scroller = (await screen.findByText("npm test")).closest(".overflow-y-auto")!;
      scroller.scrollTop = 100;
      fireEvent.scroll(scroller);
      answer = () => json(200, { steps: [{ ...command, outcome: "failed", code: 1, error: "1 failing" }] });
      await wait(STEPS_EVERY + 100);
      await screen.findByText("1 failing");
      expect(scroller.scrollTop).toBe(100);
    } finally {
      height.mockRestore();
    }
  });

  it("does not read a waiting or stuck session on a timer, only when its state changes, under one entry", async () => {
    answer = () => json(200, { steps: trail });
    const stuck: StepsOf = { ...session, glyph: "stuck", label: "Stuck" };
    const { client } = await watch(session, stuck);
    await wait(60_000);
    expect(reads).toBe(1);
    fireEvent.click(screen.getByRole("button", { name: "change state" }));
    await waitFor(() => expect(reads).toBe(2));
    await wait(60_000);
    expect(reads).toBe(2);
    expect(client.getQueryCache().findAll({ queryKey: trailQuery(session.id).queryKey })).toHaveLength(1);
  });

  it("does not read an ended session again when only its label moves, as a factory run's step does", async () => {
    answer = () => json(200, { steps: trail });
    const building: StepsOf = { ...session, glyph: "done", label: "Building" };
    await watch(building, { ...building, label: "Waiting for merge" });
    fireEvent.click(screen.getByRole("button", { name: "change state" }));
    await wait(60_000);
    expect(reads).toBe(1);
  });

  it("keeps reading a working session after a failed read, at the back-off", async () => {
    answer = () => json(500, { error: "daemon hiccup" });
    await watch(working);
    await wait(STEPS_EVERY + 100);
    expect(reads).toBe(1);
    answer = () => json(200, { steps: trail });
    await wait(RETRY_EVERY - STEPS_EVERY);
    expect(reads).toBe(2);
    await waitFor(() => expect(screen.getByRole("listitem", { name: /now add a test/ })).toBeDefined());
  });

  it("stops reading a session the daemon does not have", async () => {
    answer = () => json(404, { error: "no session here" });
    await watch(working);
    await wait(60_000);
    expect(reads).toBe(1);
  });

  it("stops reading a session whose machine runs an older Foundry", async () => {
    answer = () => json(400, { error: "unknown route" });
    await watch(working);
    await wait(60_000);
    expect(reads).toBe(1);
  });
});

describe("StepsPanel on a trail whose owner is gone", () => {
  let reads = 0;
  const wait = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
  const working: StepsOf = { ...session, glyph: "working", label: "Working" };

  function Reopened() {
    const [open, setOpen] = useState(true);
    const [of, setOf] = useState(working);
    return (
      <>
        <button type="button" onClick={() => setOpen(!open)}>
          toggle
        </button>
        <button type="button" onClick={() => setOf({ kind: "session", id: "s1", name: "opus", glyph: "ready", label: "Ready" })}>
          change state
        </button>
        {open && <StepsPanel of={of} onClose={() => {}} />}
      </>
    );
  }

  afterEach(() => {
    vi.useRealTimers();
    focusManager.setFocused(undefined);
  });

  it.each([
    [404, "no session here"],
    [400, "unknown route"],
  ])("reads a session whose owner answers %i again only when its state changes, not when the panel opens again, the window takes focus or the network comes back", async (status, message) => {
    reads = 0;
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => {
        reads += 1;
        return json(status, { error: message });
      }),
    );
    await renderApp(<Reopened />);
    await waitFor(() => expect(reads).toBe(1));
    fireEvent.click(screen.getByRole("button", { name: "toggle" }));
    await wait(10 * 60_000);
    fireEvent.click(screen.getByRole("button", { name: "toggle" }));
    act(() => {
      focusManager.setFocused(false);
      focusManager.setFocused(true);
      onlineManager.setOnline(false);
      onlineManager.setOnline(true);
    });
    await wait(STEPS_EVERY + 100);
    expect(reads).toBe(1);
    fireEvent.click(screen.getByRole("button", { name: "change state" }));
    await waitFor(() => expect(reads).toBe(2));
  });

  it.each([
    [404, "no session here"],
    [400, "unknown route"],
  ])("reads a session whose owner answered %i again when the panel opens after its state changed while it was closed", async (status, message) => {
    reads = 0;
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => {
        reads += 1;
        return json(status, { error: message });
      }),
    );
    await renderApp(<Reopened />);
    await waitFor(() => expect(reads).toBe(1));
    fireEvent.click(screen.getByRole("button", { name: "toggle" }));
    fireEvent.click(screen.getByRole("button", { name: "change state" }));
    fireEvent.click(screen.getByRole("button", { name: "toggle" }));
    await waitFor(() => expect(reads).toBe(2));
    await wait(STEPS_EVERY + 100);
    expect(reads).toBe(2);
  });
});
