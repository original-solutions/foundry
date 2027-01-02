import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ILink, ILinkProvider } from "@xterm/xterm";
import { useEffect, useState, useSyncExternalStore, type ComponentProps, type ReactNode } from "react";
import type { Changes } from "./api";
import { MAX_FILE_BYTES, SCROLLBACK_LINES } from "./generated/limits";
import { emptyState, fleet, locate, terminalRunning, type FleetState, type MachineView, type WorkspaceView } from "./fleet";
import type { AnyRecord, FactoryStatus, HostSession, ManualWorkspace } from "./api";
import { nextSteps } from "./next";
import { TerminalHeader } from "./TerminalHeader";
import { refocusTerminal } from "./panes";
import { TerminalPane } from "./TerminalPane";
import type { Glyph } from "./labels";
import { TerminalActions, useTerminalActions } from "./TerminalMenu";
import { factoryStatus, heldUp, ME, OTHER, session, settings, terminal, workspace } from "./test-fixtures";
import { expectFieldLook, fakeDaemon, FakeSocket, json, renderApp, withFleet, type Reply } from "./test-utils";

const screenOps = vi.hoisted(() => ({
  ops: [] as string[],
  typed: null as ((data: string) => void) | null,
  resized: null as (() => void) | null,
  term: null as { cols: number; rows: number } | null,
  options: null as Record<string, unknown> | null,
  focused: false,
  provider: null as ILinkProvider | null,
  rows: [] as string[],
  baseY: 0,
  drawnWith: "dom" as "dom" | "webgl",
  webgl: true,
  contextLost: null as (() => void) | null,
  charHeight: 13,
  sized: [] as string[],
  key: null as ((event: KeyboardEvent) => boolean) | null,
  wheel: null as ((event: WheelEvent) => boolean) | null,
  disposed: 0,
  proposed: { cols: 72, rows: 40 },
}));

vi.mock("@xterm/xterm", () => ({
  Terminal: class {
    cols = 80;
    rows = 24;
    options: Record<string, unknown>;
    _core = { _charSizeService: { get height() { return screenOps.charHeight; } } };
    constructor(options: Record<string, unknown>) {
      screenOps.term = this;
      screenOps.options = options;
      this.options = options;
    }
    resize(cols: number, rows: number) {
      this.cols = cols;
      this.rows = rows;
      screenOps.sized.push(`${cols}x${rows}`);
    }
    loadAddon(addon: { activate?: () => void }) {
      addon.activate?.();
    }
    open() {}
    registerLinkProvider(provider: ILinkProvider) {
      screenOps.provider = provider;
      return { dispose() {} };
    }
    buffer = {
      active: {
        type: "normal",
        get length() {
          return screenOps.rows.length;
        },
        get baseY() {
          return screenOps.baseY;
        },
        getLine: (y: number) => {
          const text = screenOps.rows[y];
          return text === undefined
            ? undefined
            : { isWrapped: false, length: text.length, getCell: (x: number) => ({ getChars: () => text[x], getWidth: () => 1 }), translateToString: (trim?: boolean) => (trim ? text.trimEnd() : text) };
        },
      },
    };
    focus() {
      screenOps.focused = true;
    }
    reset() {
      screenOps.ops.push("reset");
    }
    write(data: Uint8Array | string, done?: () => void) {
      screenOps.ops.push(`write:${typeof data === "string" ? data : new TextDecoder().decode(data)}`);
      done?.();
    }
    onData(callback: (data: string) => void) {
      screenOps.typed = callback;
      return { dispose() {} };
    }
    onResize(callback: () => void) {
      screenOps.resized = callback;
      return { dispose() {} };
    }
    modes = { applicationCursorKeysMode: false, bracketedPasteMode: true };
    paste(data: string) {
      screenOps.typed?.(`\x1b[200~${data}\x1b[201~`);
    }
    input(data: string) {
      screenOps.typed?.(data);
    }
    attachCustomKeyEventHandler(handler: (event: KeyboardEvent) => boolean) {
      screenOps.key = handler;
    }
    attachCustomWheelEventHandler(handler: (event: WheelEvent) => boolean) {
      screenOps.wheel = handler;
    }
    dispose() {
      screenOps.disposed += 1;
    }
  },
}));
vi.mock("@xterm/addon-fit", () => ({
  FitAddon: class {
    fit() {
      screenOps.sized.push("fit");
    }
    proposeDimensions() {
      return screenOps.proposed;
    }
  },
}));
vi.mock("@xterm/addon-webgl", () => ({
  WebglAddon: class {
    activate() {
      if (!screenOps.webgl) throw new Error("WebGL2 not supported");
      screenOps.drawnWith = "webgl";
    }
    onContextLoss(callback: () => void) {
      screenOps.contextLost = callback;
      return { dispose() {} };
    }
    dispose() {
      screenOps.drawnWith = "dom";
    }
  },
}));

const drawn = vi.hoisted(() => ({ keyBars: 0 }));

vi.mock("./KeyBar", async (importOriginal) => {
  const { KeyBar } = await importOriginal<typeof import("./KeyBar")>();
  return {
    KeyBar: (props: ComponentProps<typeof KeyBar>) => {
      drawn.keyBars += 1;
      return <KeyBar {...props} />;
    },
  };
});
vi.mock("./FindBar", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./FindBar")>()),
  FindBar: ({ onClose }: { onClose: () => void }) => (
    <button type="button" onClick={onClose}>
      Close find
    </button>
  ),
}));

const bytes = (text: string) => new TextEncoder().encode(text).buffer;

beforeEach(() => {
  screenOps.ops = [];
  screenOps.typed = null;
  screenOps.resized = null;
  screenOps.proposed = { cols: 72, rows: 40 };
  screenOps.term = null;
  screenOps.focused = false;
  screenOps.provider = null;
  screenOps.rows = [];
  screenOps.baseY = 0;
  screenOps.drawnWith = "dom";
  screenOps.webgl = true;
  screenOps.contextLost = null;
  screenOps.charHeight = 13;
  screenOps.sized = [];
  screenOps.key = null;
  screenOps.wheel = null;
  screenOps.disposed = 0;
  FakeSocket.install();
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

function Fleet({ children }: { children: ReactNode }) {
  return withFleet(children);
}

function mount(id = "t1", { running, glyph, here = true }: { running: boolean | undefined; glyph?: Glyph; here?: boolean } = { running: true }) {
  const client = new QueryClient();
  const view = render(<TerminalPane id={id} running={running} name="opus" glyph={glyph} here={here} />, {
    wrapper: ({ children }) => <Fleet><QueryClientProvider client={client}>{children}</QueryClientProvider></Fleet>,
  });
  return { socket: FakeSocket.last(), view };
}

describe("TerminalPane taking the session's size back", () => {
  const sizes = (socket: FakeSocket, from: number) =>
    socket.sent
      .slice(from)
      .filter((m): m is string => typeof m === "string")
      .map((m) => JSON.parse(m));

  it("sends nothing when it becomes the shown terminal again, as today, while no peek has sized the session", () => {
    const { socket, view } = mount("p1");
    act(() => socket.open());
    view.rerender(<TerminalPane id="p1" running name="opus" here active={false} />);
    const before = socket.sent.length;
    view.rerender(<TerminalPane id="p1" running name="opus" here active />);
    expect(sizes(socket, before)).toEqual([]);
  });

  it("takes the session back at its own size when it is shown again after the board's peek sized it to 12 rows", () => {
    const client = new QueryClient();
    const wrapper = ({ children }: { children: ReactNode }) => <Fleet><QueryClientProvider client={client}>{children}</QueryClientProvider></Fleet>;
    const full = render(<TerminalPane id="p2" running name="opus" here active={false} />, { wrapper });
    const socket = FakeSocket.last();
    const fullTerm = screenOps.term;
    act(() => socket.open());
    const tail = render(<TerminalPane id="p2" running name="opus" here look="flow" />, { wrapper });
    act(() => FakeSocket.last().open());
    tail.unmount();
    const before = socket.sent.length;
    full.rerender(<TerminalPane id="p2" running name="opus" here active />);
    expect(sizes(socket, before)).toEqual([{ type: "resize", cols: fullTerm?.cols, rows: fullTerm?.rows }]);
    full.rerender(<TerminalPane id="p2" running name="opus" here active={false} />);
    full.rerender(<TerminalPane id="p2" running name="opus" here active />);
    expect(sizes(socket, before)).toHaveLength(1);
  });
});

describe("TerminalPane", () => {
  it("takes the keyboard when it opens, so a picked terminal can be typed into at once", () => {
    mount();
    expect(screenOps.focused).toBe(true);
  });

  it("takes the keyboard back when a control that held it goes away, and not while a control still holds it", () => {
    mount();
    screenOps.focused = false;
    const control = document.createElement("button");
    document.body.append(control);
    control.focus();
    refocusTerminal();
    act(() => vi.runAllTimers());
    expect(screenOps.focused).toBe(false);
    control.remove();
    refocusTerminal();
    act(() => vi.runAllTimers());
    expect(screenOps.focused).toBe(true);
  });

  it("takes the keyboard back after a second terminal, such as the sign-in dialog's, has opened and closed", () => {
    mount();
    const client = new QueryClient();
    const dialog = render(<TerminalPane id="sign-in" running active here />, {
      wrapper: ({ children }) => <Fleet><QueryClientProvider client={client}>{children}</QueryClientProvider></Fleet>,
    });
    dialog.unmount();
    screenOps.focused = false;
    refocusTerminal();
    act(() => vi.runAllTimers());
    expect(screenOps.focused).toBe(true);
  });

  it("attaches to the terminal's socket, sends its size, and writes the kept screen over a reset", () => {
    const { socket } = mount("t 1/x");
    expect(socket.url).toMatch(/\/api\/terminals\/t%201%2Fx\?/);

    act(() => socket.open());
    expect(socket.sent).toEqual([JSON.stringify({ type: "resize", cols: 80, rows: 24 })]);

    act(() => socket.deliver(bytes("kept screen")));
    act(() => socket.deliver(bytes("live")));
    expect(screenOps.ops).toEqual(["reset", "write:kept screen", "write:live"]);
  });

  it("holds the lines of scrollback the holder keeps, so a reattach replays into the pane whole and find reaches all of them, and turns on the decorations find lights its hits with", () => {
    mount();
    expect(screenOps.options?.scrollback).toBeGreaterThanOrEqual(SCROLLBACK_LINES);
    expect(screenOps.options?.allowProposedApi).toBe(true);
  });

  it("draws its screen with WebGL, which keeps the page free to take keys while a busy program redraws", () => {
    mount();
    expect(screenOps.drawnWith).toBe("webgl");
  });

  it("draws with the DOM, and still shows and takes keys, where the browser has no WebGL", () => {
    screenOps.webgl = false;
    const { socket } = mount();
    act(() => socket.open());

    act(() => socket.deliver(bytes("kept screen")));
    act(() => screenOps.typed?.("y"));

    expect(screenOps.drawnWith).toBe("dom");
    expect(screenOps.ops).toEqual(["reset", "write:kept screen"]);
    expect(new TextDecoder().decode(socket.sent.at(-1) as Uint8Array)).toBe("y");
  });

  it("goes back to drawing with the DOM when the browser takes its WebGL context away", () => {
    mount();
    expect(screenOps.drawnWith).toBe("webgl");

    act(() => screenOps.contextLost?.());

    expect(screenOps.drawnWith).toBe("dom");
  });

  it("sends typed keys as bytes", () => {
    const { socket } = mount();
    act(() => socket.open());

    act(() => screenOps.typed?.("ls\r"));

    expect(new TextDecoder().decode(socket.sent.at(-1) as Uint8Array)).toBe("ls\r");
  });

  it("attaches again after a 1013 and resets for the screen it is sent again", () => {
    const { socket: first } = mount();
    act(() => first.open());
    act(() => first.deliver(bytes("a")));

    act(() => first.end(1013, "fell behind"));
    act(() => vi.advanceTimersByTime(1000));
    const second = FakeSocket.last();
    expect(second).not.toBe(first);
    act(() => second.open());
    act(() => second.deliver(bytes("a again")));

    expect(screenOps.ops).toEqual(["reset", "write:a", "reset", "write:a again"]);
  });

  it("says the terminal ended on 1000, in the sidebar's word, and does not attach again", () => {
    const { socket } = mount();
    act(() => socket.open());

    act(() => socket.end(1000, "exited"));
    act(() => vi.advanceTimersByTime(60_000));

    expect(screen.getByText("Ended")).toBeDefined();
    expect(FakeSocket.all).toHaveLength(1);
  });

  it("shows the reason of a 1011 and does not attach again", () => {
    const { socket } = mount();
    act(() => socket.open());

    act(() => socket.end(1011, "holder gone"));
    act(() => vi.advanceTimersByTime(60_000));

    expect(screen.getByText("holder gone")).toBeDefined();
    expect(FakeSocket.all).toHaveLength(1);
  });

  it("reconnects after the socket drops, as when the daemon restarts, and says so meanwhile", () => {
    const { socket } = mount();
    act(() => socket.open());

    act(() => socket.end(1006));
    expect(screen.getByText(/reconnecting/i)).toBeDefined();
    act(() => vi.advanceTimersByTime(10_000));
    const again = FakeSocket.last();
    expect(again).not.toBe(socket);

    act(() => again.open());
    expect(screen.queryByText(/reconnecting/i)).toBeNull();
  });

  it("keeps trying a terminal it cannot attach yet, and says so", () => {
    const { socket } = mount();

    act(() => socket.end(1006));
    expect(screen.getByText(/not attached yet/i)).toBeDefined();
    act(() => vi.advanceTimersByTime(10_000));

    expect(FakeSocket.all.length).toBeGreaterThan(1);
  });

  it("shows input the terminal refused", () => {
    const { socket } = mount();
    act(() => socket.open());

    act(() => socket.deliver(JSON.stringify({ type: "error", error: "terminal has exited" })));

    expect(screen.getByText("terminal has exited")).toBeDefined();
  });

  it("keeps reconnecting after a drop for as long as its terminal is listed as running", () => {
    const { socket } = mount();
    act(() => socket.open());
    act(() => socket.end(1006));

    for (let second = 0; second < 60; second += 5) {
      act(() => vi.advanceTimersByTime(5_000));
      act(() => FakeSocket.last().end(1006));
    }
    const count = FakeSocket.all.length;
    act(() => vi.advanceTimersByTime(5_000));

    expect(FakeSocket.all.length).toBeGreaterThan(count);
    expect(screen.getByText(/reconnecting/i)).toBeDefined();
  });

  it("stops trying once its terminal is no longer listed as running, and says so", () => {
    const { socket, view } = mount();
    act(() => socket.open());

    view.rerender(<TerminalPane id="t1" running={false} />);
    act(() => socket.end(1013));
    act(() => vi.advanceTimersByTime(60_000));

    expect(FakeSocket.all).toHaveLength(1);
    expect(screen.getByText(/no longer running/i)).toBeDefined();
  });

  it("says a terminal it never attached is not available here after about ten seconds, and keeps trying every 5 s", () => {
    mount();

    for (let i = 0; i < 20; i++) {
      act(() => FakeSocket.last().end(1006));
      act(() => vi.advanceTimersByTime(5_000));
    }
    expect(screen.getByText(/not available here/i)).toBeDefined();
    const count = FakeSocket.all.length;
    act(() => FakeSocket.last().end(1006));
    act(() => vi.advanceTimersByTime(5_000));

    expect(FakeSocket.all).toHaveLength(count + 1);
  });

  it("says the size of its screen when it attaches, so the owner sends only what fits it", () => {
    const { socket } = mount();

    expect(socket.url).toMatch(/\/api\/terminals\/t1\?cols=80&rows=24$/);
  });

  it("sends the new size when the terminal is resized", () => {
    const { socket } = mount();
    act(() => socket.open());

    screenOps.term!.cols = 120;
    screenOps.term!.rows = 40;
    act(() => screenOps.resized?.());

    expect(socket.sent.at(-1)).toBe(JSON.stringify({ type: "resize", cols: 120, rows: 40 }));
  });

  it("keeps reattaching after a drop while the state has not synced yet", () => {
    const { socket } = mount("t1", { running: undefined });
    act(() => socket.open());

    act(() => socket.end(1006));
    act(() => vi.advanceTimersByTime(5_000));
    const second = FakeSocket.last();
    expect(second).not.toBe(socket);
    act(() => second.open());

    act(() => second.end(1013));
    act(() => vi.advanceTimersByTime(5_000));
    const third = FakeSocket.last();
    expect(third).not.toBe(second);
    act(() => third.open());

    expect(screen.queryByText(/no longer running/i)).toBeNull();
  });

  it("attaches once the daemon is back, however long it was down, while its terminal is listed as running", () => {
    mount();
    for (let i = 0; i < 24; i++) {
      act(() => FakeSocket.last().end(1006));
      act(() => vi.advanceTimersByTime(5_000));
    }
    expect(screen.getByText(/not available here/i)).toBeDefined();

    act(() => FakeSocket.last().open());

    expect(screen.queryByText(/not available here/i)).toBeNull();
  });

  it("stops trying a terminal it never attached once the state no longer lists it as running", () => {
    const { view } = mount();
    act(() => FakeSocket.last().end(1006));

    view.rerender(<TerminalPane id="t1" running={false} />);
    const count = FakeSocket.all.length;
    act(() => vi.advanceTimersByTime(60_000));

    expect(FakeSocket.all).toHaveLength(count);
    expect(screen.getByText(/no longer running/i)).toBeDefined();
  });

  it("backs off a client the holder cuts off again and again", () => {
    mount();
    for (let step = 0; step < 100; step++) {
      const socket = FakeSocket.last();
      if (socket.readyState === FakeSocket.CONNECTING) {
        act(() => socket.open());
        act(() => socket.deliver(bytes("screen")));
        act(() => socket.end(1013));
      }
      act(() => vi.advanceTimersByTime(100));
    }

    expect(FakeSocket.all.length).toBeLessThan(10);
  });

  it("reattaches quickly after a drop that ends a long, steady connection", () => {
    const { socket } = mount();
    act(() => socket.open());
    for (let i = 0; i < 2; i++) {
      act(() => FakeSocket.last().end(1006));
      act(() => vi.advanceTimersByTime(5_000));
      act(() => FakeSocket.last().open());
    }
    act(() => FakeSocket.last().deliver(bytes("screen")));
    act(() => vi.advanceTimersByTime(60_000));
    const steady = FakeSocket.last();

    act(() => steady.end(1006));
    act(() => vi.advanceTimersByTime(600));

    expect(FakeSocket.last()).not.toBe(steady);
  });

  it("leaves the old terminal alone once the selection changes, even when its close arrives late", () => {
    const { socket: old, view } = mount("t1");

    view.rerender(<TerminalPane id="t2" running />);
    const next = FakeSocket.last();
    expect(next.url).toMatch(/\/api\/terminals\/t2\?/);
    act(() => next.open());
    expect(old.readyState).toBe(FakeSocket.CLOSING);
    act(() => vi.advanceTimersByTime(60_000));

    expect(old.readyState).toBe(FakeSocket.CLOSED);
    expect(FakeSocket.all.filter((s) => /\/t1\?/.test(s.url))).toHaveLength(1);
    expect(screen.queryByText(/reconnecting|trying again/i)).toBeNull();
  });

  it("does not reconnect the old terminal when the selection changes while it waits to reconnect", () => {
    const { socket: old, view } = mount("t1");
    act(() => old.end(1006));

    view.rerender(<TerminalPane id="t2" running />);
    act(() => FakeSocket.last().open());
    act(() => vi.advanceTimersByTime(60_000));

    expect(FakeSocket.all.filter((s) => /\/t1\?/.test(s.url))).toHaveLength(1);
    expect(screen.queryByText(/reconnecting|trying again/i)).toBeNull();
  });

  it("closes the old socket and attaches the new terminal when the selection changes", () => {
    const { socket, view } = mount("t1");
    act(() => socket.open());

    view.rerender(<TerminalPane id="t2" running />);

    expect(socket.readyState).toBe(FakeSocket.CLOSING);
    expect(FakeSocket.last().url).toMatch(/\/api\/terminals\/t2\?/);
  });

  describe("touch keys", () => {
    const sent = (socket: FakeSocket) => socket.sent.filter((d) => typeof d !== "string").map((d) => new TextDecoder().decode(d as Uint8Array));

    it("sends the keys a phone keyboard lacks, as a keyboard would", () => {
      const { socket } = mount();
      act(() => socket.open());

      fireEvent.click(screen.getByRole("button", { name: "Escape" }));
      fireEvent.click(screen.getByRole("button", { name: "Up" }));
      fireEvent.click(screen.getByRole("button", { name: "Shift+Tab" }));

      expect(sent(socket)).toEqual(["\x1b", "\x1b[A", "\x1b[Z"]);
    });

    it("sends a written message as one paste and then Enter, and clears the box", () => {
      const { socket } = mount();
      act(() => socket.open());

      const box = screen.getByRole("textbox", { name: "Message opus" });
      expectFieldLook(box);
      fireEvent.change(box, { target: { value: "say hi" } });
      fireEvent.click(screen.getByRole("button", { name: "Send" }));

      expect(sent(socket)).toEqual(["\x1b[200~say hi\x1b[201~", "\r"]);
      expect((box as HTMLInputElement).value).toBe("");
    });

    it("sends on Enter in the box, and sends nothing for an empty box", () => {
      const { socket } = mount();
      act(() => socket.open());

      const box = screen.getByRole("textbox", { name: "Message opus" });
      fireEvent.keyDown(box, { key: "Enter" });
      expect(sent(socket)).toEqual([]);
      fireEvent.change(box, { target: { value: "ls" } });
      fireEvent.keyDown(box, { key: "Enter" });

      expect(sent(socket)).toEqual(["\x1b[200~ls\x1b[201~", "\r"]);
    });

    it("offers one-tap answers while the session waits for you", () => {
      const { socket } = mount("t1", { running: true, glyph: "waiting" });
      act(() => socket.open());

      fireEvent.click(screen.getByRole("button", { name: "Answer 1" }));

      expect(sent(socket)).toEqual(["1"]);
    });

    it("offers no answers while the session works", () => {
      mount("t1", { running: true, glyph: "working" });
      expect(screen.queryByRole("button", { name: "Answer 1" })).toBeNull();
    });

    it("leads with an idle session's next steps, and one types its prompt and presses Enter", async () => {
      vi.useRealTimers();
      const dirty = { base: "main", commits: [], files: [{ path: "a.md", from: null, status: "modified", added: 1, removed: 0, uncommitted: true, patch: null }] };
      const quiet = { branch: "b", pushed: false, unpushed: 0, pr: null, unreachable: false };
      vi.stubGlobal("fetch", vi.fn(async (url: string) => json(200, url === "/api/workspaces/w1/changes" ? dirty : quiet)));
      render(
        <Fleet><QueryClientProvider client={new QueryClient()}>
          <TerminalPane id="t1" running name="opus" glyph="ready" here workspace="w1" />
        </QueryClientProvider></Fleet>,
      );
      const socket = FakeSocket.last();
      act(() => socket.open());

      fireEvent.click(await screen.findByRole("button", { name: "Commit 1 file" }));

      expect(sent(socket)).toEqual([`\x1b[200~${nextSteps(dirty as Changes)[0].prompt}\x1b[201~`, "\r"]);
    });

    it("offers no next steps while the session works, nor for a terminal on another machine", () => {
      vi.stubGlobal("fetch", vi.fn(async () => Promise.reject(new Error("unexpected request"))));
      const client = new QueryClient();
      const { rerender } = render(
        <Fleet><QueryClientProvider client={client}>
          <TerminalPane id="t1" running name="opus" glyph="working" here workspace="w1" />
        </QueryClientProvider></Fleet>,
      );
      rerender(
        <Fleet><QueryClientProvider client={client}>
          <TerminalPane id="t1" running name="opus" glyph="ready" here={false} workspace="w1" />
        </QueryClientProvider></Fleet>,
      );
      expect(screen.queryByRole("group", { name: "Next for opus" })).toBeNull();
      expect(fetch).not.toHaveBeenCalled();
    });

    describe("a gate workspace's terminal", () => {
      const boxFor = (name: string, command: boolean) => {
        const { unmount } = render(
          <Fleet><QueryClientProvider client={new QueryClient()}>
            <TerminalPane id="t1" running name={name} command={command} />
          </QueryClientProvider></Fleet>,
        );
        const box = screen.getByRole("textbox", { name: `Message ${name}` });
        const look = [box.getAttribute("placeholder"), box.getAttribute("autocapitalize"), box.getAttribute("autocorrect"), box.getAttribute("spellcheck")];
        unmount();
        return look;
      };

      it("takes a command in its box, as a shell does, with nothing capitalized or corrected, whatever it is named", () => {
        expect(boxFor("gate 2", true)).toEqual(["Type a command…", "off", "off", "false"]);
        expect(boxFor("shell", true)).toEqual(["Type a command…", "off", "off", "false"]);
        expect(boxFor("opus", false)).toEqual(["Message opus…", "sentences", "on", "true"]);
      });
    });

    it("goes away once the terminal is no longer running", () => {
      mount("t1", { running: false });
      expect(screen.queryByRole("toolbar")).toBeNull();
    });

    it("does not raise a touch keyboard over the screen when a terminal opens", () => {
      vi.stubGlobal("matchMedia", (query: string) => ({ matches: query === "(pointer: coarse)" }));
      mount();
      expect(screenOps.focused).toBe(false);
    });
  });

  describe("handing it files", () => {
    const sent = (socket: FakeSocket) => socket.sent.filter((d) => typeof d !== "string").map((d) => new TextDecoder().decode(d as Uint8Array));
    const shot = () => new File(["png"], "shot.png", { type: "image/png" });
    const files = (...list: File[]) => ({ types: ["Files"], files: list, items: list.map(() => ({ kind: "file" })) });
    const keeps = () => {
      let n = 0;
      const fetch = vi.fn(async (url: string) => json(201, { path: `/data/t1.files/${new URL(url, "http://x").searchParams.get("name")}${n++ ? `-${n}` : ""}` }));
      vi.stubGlobal("fetch", fetch);
      return fetch;
    };
    const pane = () => screen.getByTestId("terminal-pane");

    it("shows where a dragged file goes, and dropping it sends it and types its path for you to finish, without Enter", async () => {
      const fetch = keeps();
      const { socket } = mount();
      act(() => socket.open());

      fireEvent.dragEnter(pane(), { dataTransfer: files(shot()) });
      expect(screen.getByText("Drop to hand opus this file")).toBeTruthy();
      await act(async () => {
        fireEvent.drop(pane(), { dataTransfer: files(shot()) });
      });

      expect(fetch).toHaveBeenCalledWith("/api/terminals/t1/files?name=shot.png", expect.objectContaining({ method: "POST" }));
      expect(sent(socket)).toEqual(["\x1b[200~/data/t1.files/shot.png \x1b[201~"]);
      expect(screen.queryByText("Drop to hand opus this file")).toBeNull();
    });

    it("types every path of several files dropped at once, in order", async () => {
      keeps();
      const { socket } = mount();
      act(() => socket.open());

      await act(async () => {
        fireEvent.drop(pane(), { dataTransfer: files(shot(), new File(["a"], "notes.txt")) });
      });

      expect(sent(socket)).toEqual(["\x1b[200~/data/t1.files/shot.png /data/t1.files/notes.txt-2 \x1b[201~"]);
    });

    it("sends a pasted screenshot the same way, and leaves pasted text to the terminal", async () => {
      const fetch = keeps();
      const { socket } = mount();
      act(() => socket.open());

      await act(async () => {
        fireEvent.paste(pane(), { clipboardData: { files: [shot()], getData: () => "" } });
      });
      expect(sent(socket)).toEqual(["\x1b[200~/data/t1.files/shot.png \x1b[201~"]);

      fireEvent.paste(pane(), { clipboardData: { files: [], getData: () => "hello" } });
      expect(fetch).toHaveBeenCalledTimes(1);
    });

    it("does not send a file over the daemon's limit, and says why, while a file of exactly the limit is sent", async () => {
      const fetch = keeps();
      const { socket } = mount();
      act(() => socket.open());
      const big = new File(["x"], "video.mov");
      Object.defineProperty(big, "size", { value: MAX_FILE_BYTES + 1 });

      await act(async () => {
        fireEvent.drop(pane(), { dataTransfer: files(big) });
      });

      expect(fetch).not.toHaveBeenCalled();
      expect(sent(socket)).toEqual([]);
      expect(screen.getByText(`video.mov is over ${MAX_FILE_BYTES >> 20} MB; nothing was sent`)).toBeTruthy();

      const exact = new File(["x"], "exact.mov");
      Object.defineProperty(exact, "size", { value: MAX_FILE_BYTES });
      await act(async () => {
        fireEvent.drop(pane(), { dataTransfer: files(exact) });
      });
      expect(fetch).toHaveBeenCalledTimes(1);
    });

    it("says what the daemon refused, and types nothing", async () => {
      vi.stubGlobal("fetch", vi.fn(async () => json(500, { error: "the file could not be kept: disk full" })));
      const { socket } = mount();
      act(() => socket.open());

      await act(async () => {
        fireEvent.drop(pane(), { dataTransfer: files(shot()) });
      });

      expect(sent(socket)).toEqual([]);
      expect(screen.getByText("Could not send shot.png: the file could not be kept: disk full")).toBeTruthy();
    });

    it("says the daemon's sentence when the files kept on the machine are at their budget, and types nothing", async () => {
      vi.stubGlobal("fetch", vi.fn(async () => json(507, { error: "the files sent to this machine's terminals, workspaces and shares are at most 1 GB in all: end or clear a terminal, archive a workspace or wait for a share to expire after a day to free room" })));
      const { socket } = mount();
      act(() => socket.open());

      await act(async () => {
        fireEvent.drop(pane(), { dataTransfer: files(shot()) });
      });

      expect(sent(socket)).toEqual([]);
      expect(screen.getByText("Could not send shot.png: the files sent to this machine's terminals, workspaces and shares are at most 1 GB in all: end or clear a terminal, archive a workspace or wait for a share to expire after a day to free room")).toBeTruthy();
    });

    it("takes no files for a terminal on another machine, and says so instead of letting the browser open the file", () => {
      const fetch = keeps();
      mount("t1", { running: true, here: false });

      fireEvent.dragEnter(pane(), { dataTransfer: files(shot()) });
      expect(screen.getByText("Files go only to terminals on this machine")).toBeTruthy();
      const drop = new Event("drop", { bubbles: true, cancelable: true });
      Object.assign(drop, { dataTransfer: files(shot()) });
      pane().dispatchEvent(drop);

      expect(drop.defaultPrevented).toBe(true);
      expect(fetch).not.toHaveBeenCalled();
    });

    it("on a phone, the key bar's clip picks files to send", async () => {
      keeps();
      const { socket } = mount();
      act(() => socket.open());

      const picker = screen.getByLabelText("Attach files for opus");
      await act(async () => {
        fireEvent.change(picker, { target: { files: [shot()] } });
      });

      expect(sent(socket)).toEqual(["\x1b[200~/data/t1.files/shot.png \x1b[201~"]);
    });
  });

  describe("what Claude prints can be opened", () => {
    const patch = "@@ -1,2 +1,2 @@\n-export const version = \"1.3.0\";\n+export const version = \"1.4.0\";\n same";
    const changes = {
      base: "main",
      commits: [],
      files: [{ path: "src/version.ts", from: null, status: "modified", added: 1, removed: 1, uncommitted: true, patch }],
    };
    const linksOn = (y: number) =>
      new Promise<ILink[] | undefined>((done) => {
        screenOps.provider!.provideLinks(y + 1, done);
      });
    const click = (modifiers: Partial<MouseEvent> = {}) => ({ clientX: 100, clientY: 100, metaKey: false, ctrlKey: false, ...modifiers }) as MouseEvent;
    const open = (onFile = vi.fn(), here = true) => {
      vi.useRealTimers();
      const fetch = vi.fn(async (url: string) => (url === "/api/workspaces/w1/changes" ? json(200, changes) : json(404, {})));
      vi.stubGlobal("fetch", fetch);
      render(
        <Fleet><QueryClientProvider client={new QueryClient()}>
          <TerminalPane id="t1" running name="opus" glyph="ready" here={here} changesOf="w1" onFile={onFile} />
        </QueryClientProvider></Fleet>,
      );
      return { fetch, onFile };
    };

    it("finds a web address on a line, and Cmd- or Ctrl-click opens it in a new tab; a plain click selects as before", async () => {
      const opened = vi.fn();
      vi.stubGlobal("open", opened);
      open();
      screenOps.rows = ["● Opened https://github.com/o/r/pull/12."];

      const [link] = (await linksOn(0))!;
      expect(link.text).toBe("https://github.com/o/r/pull/12");
      expect(link.range).toEqual({ start: { x: 10, y: 1 }, end: { x: 39, y: 1 } });

      link.activate(click(), link.text);
      expect(opened).not.toHaveBeenCalled();
      link.activate(click({ metaKey: true }), link.text);
      link.activate(click({ ctrlKey: true }), link.text);
      expect(opened).toHaveBeenCalledTimes(2);
      expect(opened).toHaveBeenCalledWith("https://github.com/o/r/pull/12", "_blank", "noopener,noreferrer");
    });

    it("opens a link a program marks (OSC 8) only when it is a web address, and only on Cmd- or Ctrl-click", () => {
      const opened = vi.fn();
      vi.stubGlobal("open", opened);
      open();
      const marked = screenOps.options!.linkHandler as { activate: (event: MouseEvent, text: string) => void };

      marked.activate(click({ metaKey: true }), "javascript:alert(1)");
      marked.activate(click({ metaKey: true }), "file:///etc/passwd");
      marked.activate(click({ ctrlKey: true }), "data:text/html,<script>1</script>");
      marked.activate(click(), "https://example.com/x");
      expect(opened).not.toHaveBeenCalled();

      marked.activate(click({ metaKey: true }), "https://example.com/x");
      marked.activate(click({ ctrlKey: true }), "http://localhost:3000/");
      expect(opened.mock.calls).toEqual([
        ["https://example.com/x", "_blank", "noopener,noreferrer"],
        ["http://localhost:3000/", "_blank", "noopener,noreferrer"],
      ]);
    });

    it("shows a web address's hint above a dialog while the pointer rests on it", async () => {
      open();
      screenOps.rows = ["● Opened https://github.com/o/r/pull/12."];

      const [link] = (await linksOn(0))!;
      act(() => link.hover!(click(), link.text));

      const peek = screen.getByRole("tooltip");
      expect(peek.parentElement).toBe(document.body);
      expect(peek.classList).toContain("z-[60]");
      expect(peek.textContent).toContain("github.com/o/r/pull/12");
      expect(peek.textContent).toContain("click to open in a new tab");
    });

    it("finds a file its workspace changed, shows its diff while the pointer rests on it, and Cmd-click opens it in Changes", async () => {
      const { onFile } = open();
      screenOps.rows = ["● Update(src/version.ts)"];

      const [link] = (await linksOn(0))!;
      expect(link.text).toBe("src/version.ts");

      act(() => link.hover!(click(), link.text));
      const peek = screen.getByRole("tooltip");
      expect(peek.parentElement).toBe(document.body);
      expect(peek.textContent).toContain("src/version.ts");
      expect(peek.textContent).toContain("+1");
      expect(peek.textContent).toContain("uncommitted");
      expect(peek.textContent).toContain('export const version = "1.4.0";');
      expect(peek.textContent).toContain("click to open in Changes");

      act(() => link.leave!(click(), link.text));
      expect(screen.queryByRole("tooltip")).toBeNull();

      act(() => link.activate(click({ metaKey: true }), link.text));
      expect(onFile).toHaveBeenCalledWith("src/version.ts");
    });

    it("asks for the workspace's changes only for a line that names a file, and reads them once for many lines", async () => {
      const { fetch } = open();
      screenOps.rows = ["Done.", "edited src/version.ts", "and README.md"];

      expect(await linksOn(0)).toEqual([]);
      expect(fetch).not.toHaveBeenCalled();
      await linksOn(1);
      await linksOn(2);
      expect(fetch.mock.calls.map(([url]) => url)).toEqual(["/api/workspaces/w1/changes"]);
    });

    it("links no files for a terminal on another machine, whose changes this daemon cannot read", async () => {
      const { fetch } = open(vi.fn(), false);
      screenOps.rows = ["edited src/version.ts at https://example.com"];

      expect((await linksOn(0))!.map((l) => l.text)).toEqual(["https://example.com"]);
      expect(fetch).not.toHaveBeenCalled();
    });
  });
});

describe("TerminalPane of a sign-in terminal on another machine", () => {
  const client = new QueryClient();
  const wrapper = ({ children }: { children: ReactNode }) => <Fleet><QueryClientProvider client={client}>{children}</QueryClientProvider></Fleet>;

  it("names the machine the terminal is on to the socket, so this daemon can relay a terminal it has no record of", () => {
    render(<TerminalPane id="t1" running machine="m 2" />, { wrapper });
    const url = new URL(FakeSocket.last().url);
    expect(url.pathname).toBe("/api/terminals/t1");
    expect(url.searchParams.get("machine")).toBe("m 2");
    expect(url.searchParams.get("cols")).not.toBeNull();
  });

  it("names no machine when it is not given one", () => {
    render(<TerminalPane id="t1" running />, { wrapper });
    expect(new URL(FakeSocket.last().url).searchParams.has("machine")).toBe(false);
  });

  it("says it ended on a 1000 and on a 1011, and not on a drop it retries", () => {
    const ended = vi.fn();
    render(<TerminalPane id="t1" running onEnded={ended} />, { wrapper });
    const first = FakeSocket.last();
    act(() => first.open());
    act(() => first.end(1006));
    expect(ended).not.toHaveBeenCalled();
    act(() => vi.advanceTimersByTime(60_000));
    const second = FakeSocket.last();
    act(() => second.open());
    act(() => second.end(1000, "exited"));
    expect(ended).toHaveBeenCalledTimes(1);

    const failed = vi.fn();
    render(<TerminalPane id="t2" running onEnded={failed} />, { wrapper });
    const third = FakeSocket.last();
    act(() => third.open());
    act(() => third.end(1011, "holder gone"));
    expect(failed).toHaveBeenCalledTimes(1);
  });
});

describe("relay session terminal", () => {
  const hostSession = (over: Partial<HostSession> = {}): HostSession => ({
    session: "s1",
    generation: 1,
    owner: "m1",
    workspace: "w1",
    project: "p1",
    task: { kind: "manual" },
    state: "idle",
    offset: 0,
    prompts: 0,
    steps: { launch: 0, capture: 0, kill: 0, wake: 0 },
    keyboard: { holder: "person" },
    power: "running",
    ...over,
  });
  const synced = (hostSessions?: HostSession[]): FleetState => ({ ...emptyState, synced: true, hostSessions });
  const workspace = (over: Partial<WorkspaceView> = {}): WorkspaceView => ({ id: "w1", name: "vims-one", branch: "main", base: "abc1234", project: "foundry", projectId: "p1", sessions: [], shells: [], ...over });
  const machine = (workspaces: WorkspaceView[]): MachineView => ({ id: "m1", name: "mac", listed: true, status: "online", sample: null, workspaces });

  it("is running while its newest generation is live, and not once that one has finished", () => {
    expect(terminalRunning(synced([hostSession()]), "s1")).toBe(true);
    expect(terminalRunning(synced([hostSession({ state: "working" })]), "s1")).toBe(true);
    expect(terminalRunning(synced([hostSession({ state: "finished" })]), "s1")).toBe(false);
    expect(terminalRunning(synced([hostSession({ generation: 1 }), hostSession({ generation: 2, state: "failed" })]), "s1")).toBe(false);
    expect(terminalRunning(synced([hostSession({ generation: 2 }), hostSession({ generation: 1, state: "failed" })]), "s1")).toBe(true);
  });

  it("is unknown before the fleet has synced", () => {
    expect(terminalRunning({ ...synced([hostSession()]), synced: false }, "s1")).toBeUndefined();
  });

  it("is not running for a session nobody knows", () => {
    expect(terminalRunning(synced([hostSession()]), "other")).toBe(false);
  });

  it("is located by its session id, with its owner machine and workspace name", () => {
    const found = locate([machine([workspace()])], "s1", [hostSession()]);
    expect(found?.machine.id).toBe("m1");
    expect(found?.workspace.name).toBe("vims-one");
    expect(found?.session).toBe("s1");
  });

  it("is located by the manual workspace when the owner's view lacks that workspace", () => {
    const manual: ManualWorkspace = { workspace: "w1", owner: "m1", name: "vims-two", project: "p1", branch: "feature", source: "x", power: "running" };
    const found = locate([machine([])], "s1", [hostSession()], [manual]);
    expect(found?.workspace.name).toBe("vims-two");
    expect(found?.workspace.branch).toBe("feature");
  });

  it("is not located when its owner is unknown, and sessions are optional", () => {
    expect(locate([], "s1", [hostSession()])).toBeUndefined();
    expect(locate([machine([workspace()])], "s1")).toBeUndefined();
  });

  describe("header", () => {
    const relayLocated = () => ({ ...locate([machine([workspace({ sessions: [], shells: [] })])], "s1", [hostSession()])! });
    const own = () => {
      const w = workspace({ sessions: [], shells: [] });
      const m = machine([w]);
      return { machine: m, workspace: w, name: w.name, label: "idle", fullLabel: "idle", glyph: "idle" } as unknown as ReturnType<typeof relayLocated>;
    };
    const show = async (located: ReturnType<typeof relayLocated>) => {
      vi.useRealTimers();
      vi.stubGlobal(
        "fetch",
        vi.fn(async (url: string) => (url === "/api/machine" ? json(200, { id: "m1" }) : json(200, { base: "main", commits: [], files: [] }))),
      );
      await renderApp(<TerminalHeader id="s1" located={located} onJump={() => {}} onChanges={() => {}} onSteps={() => {}} onFind={() => {}} />);
      return screen.findByRole("banner", { name: "Open terminal" });
    };

    it("offers the tab strip, Changes and Steps on a terminal that is not a relay session", async () => {
      const bar = await show(own());
      expect(within(bar).getByRole("tablist")).toBeDefined();
      expect(within(bar).getByRole("button", { name: /Changes/ })).toBeDefined();
      expect(within(bar).getByRole("button", { name: "Steps" })).toBeDefined();
    });

    it("hides the tab strip, Changes and Steps on a relay session", async () => {
      const located = relayLocated();
      expect(located.relay).toBe(true);
      const bar = await show(located);
      expect(within(bar).queryByRole("tablist")).toBeNull();
      expect(within(bar).queryByRole("button", { name: /Changes/ })).toBeNull();
      expect(within(bar).queryByRole("button", { name: "Steps" })).toBeNull();
    });
  });
});

describe("TerminalPane in the Flow peek's look", () => {
  const peek = () => {
    const client = new QueryClient();
    const view = render(<TerminalPane id="t1" running={true} name="claude" here look="flow" />, {
      wrapper: ({ children }) => <Fleet><QueryClientProvider client={client}>{children}</QueryClientProvider></Fleet>,
    });
    return { socket: FakeSocket.last(), view };
  };
  const lines = (n: number) => Array.from({ length: n }, (_, i) => `line ${i + 1}`);

  const tokens = (text: string, term: string, mono = '"JetBrains Mono", ui-monospace, monospace') => {
    document.documentElement.style.setProperty("--flow-term-text", text);
    document.documentElement.style.setProperty("--flow-term", term);
    document.documentElement.style.setProperty("--font-flow-mono", mono);
  };
  beforeEach(() => tokens("#C9CDD3", "#08090A"));
  afterEach(() => {
    document.documentElement.style.removeProperty("--flow-term-text");
    document.documentElement.style.removeProperty("--flow-term");
    document.documentElement.style.removeProperty("--font-flow-mono");
  });

  it("draws in the bundled JetBrains Mono at 11 px on the Flow terminal colours, with rows 18 px high", () => {
    peek();
    expect(screenOps.options?.fontFamily).toBe('"JetBrains Mono", ui-monospace, monospace');
    expect(screenOps.options?.fontSize).toBe(11);
    expect(screenOps.options?.theme).toEqual({ foreground: "#C9CDD3", background: "#08090A" });
    expect(screenOps.options?.lineHeight).toBe(1.385);
  });

  it("keeps today's font, size and colours without the look", () => {
    mount();
    expect(screenOps.options?.fontFamily).toBe("ui-monospace, Menlo, monospace");
    expect(screenOps.options?.fontSize).toBe(13);
    expect(screenOps.options?.theme).toBeUndefined();
    expect(screenOps.options?.lineHeight).toBeUndefined();
    expect(screenOps.sized).toContain("fit");
  });

  it("pads the tail 10 px by 12 px, draws on the Flow terminal colour, and shows no key bar", () => {
    const { view } = peek();
    const pane = screen.getByTestId("terminal-pane");
    expect(pane.className).toContain("bg-(--flow-term)");
    expect(pane.className).not.toContain("bg-black");
    expect(view.container.querySelector(".px-3.py-2\\.5")).not.toBeNull();
    expect(screen.queryByRole("toolbar")).toBeNull();
  });

  it("leaves the keyboard on the page, so Esc and the board's keys stay the peek's", () => {
    peek();
    expect(screenOps.focused).toBe(false);
  });

  const box = () => screen.getByTestId("terminal-pane").querySelector(".px-3.py-2\\.5 > div") as HTMLElement;
  const shownRows = () => box().style.height;

  it("shows one 18 px row for an empty screen, and attaches the terminal at 12 rows", () => {
    const { socket } = peek();
    expect(shownRows()).toBe("18px");
    expect(box().className).toContain("overflow-hidden");
    expect(screenOps.term?.rows).toBe(12);
    expect(screenOps.term?.cols).toBe(72);
    expect(socket.url).toContain("cols=72&rows=12");
  });

  it("shows as many rows as the written lines", () => {
    const { socket } = peek();
    act(() => socket.open());
    screenOps.rows = lines(4);
    act(() => socket.deliver(bytes("four lines")));
    expect(shownRows()).toBe("72px");
  });

  it("does not count a blank line after the last written one", () => {
    const { socket } = peek();
    act(() => socket.open());
    screenOps.rows = [...lines(4), "   "];
    act(() => socket.deliver(bytes("four lines and a blank")));
    expect(shownRows()).toBe("72px");
  });

  it("stops at 12 rows", () => {
    const { socket } = peek();
    act(() => socket.open());
    screenOps.rows = lines(20);
    screenOps.baseY = 8;
    act(() => socket.deliver(bytes("twenty lines")));
    expect(shownRows()).toBe("216px");
  });

  it("counts the visible lines only, so a screen cleared after scrolling shrinks the box", () => {
    const { socket } = peek();
    act(() => socket.open());
    screenOps.rows = [...lines(14), ...Array.from({ length: 10 }, () => "")];
    screenOps.baseY = 12;
    act(() => socket.deliver(bytes("cleared after scrolling")));
    expect(shownRows()).toBe("36px");
  });

  it("shrinks when a rewrite clears lines, and sizes the session to its 12-row view while open, as the board's peek does", () => {
    const { socket } = peek();
    act(() => socket.open());
    screenOps.rows = lines(6);
    act(() => socket.deliver(bytes("six lines")));
    expect(shownRows()).toBe("108px");
    screenOps.rows = [...lines(2), "", "", "", ""];
    act(() => socket.deliver(bytes("cleared")));
    expect(shownRows()).toBe("36px");
    expect(screenOps.term?.rows).toBe(12);
    act(() => screenOps.resized?.());
    const sizes = socket.sent.filter((m): m is string => typeof m === "string");
    expect(sizes.length).toBeGreaterThan(0);
    for (const size of sizes) expect(JSON.parse(size)).toEqual({ type: "resize", cols: 72, rows: 12 });
  });

  it("takes its colours and its mono font from the Flow tokens", () => {
    tokens("#112233", "#445566", '"Other Mono", monospace');
    peek();
    expect(screenOps.options?.theme).toEqual({ foreground: "#112233", background: "#445566" });
    expect(screenOps.options?.fontFamily).toBe('"Other Mono", monospace');
  });

  it("keeps xterm's own line height until the character is measured, then makes rows 18 px", () => {
    screenOps.charHeight = 0;
    const { socket } = peek();
    expect(screenOps.options?.lineHeight).toBeUndefined();
    screenOps.charHeight = 13;
    act(() => socket.open());
    act(() => socket.deliver(bytes("first output")));
    expect(screenOps.options?.lineHeight).toBe(1.385);
  });

  it("finds the character height where the installed xterm keeps it", async () => {
    vi.stubGlobal("matchMedia", () => ({ matches: false, addListener() {}, removeListener() {}, addEventListener() {}, removeEventListener() {} }));
    const { Terminal } = await vi.importActual<typeof import("@xterm/xterm")>("@xterm/xterm");
    const term = new Terminal();
    const box = document.createElement("div");
    document.body.append(box);
    term.open(box);
    const measured = (term as unknown as { _core?: { _charSizeService?: { height?: number } } })._core?._charSizeService?.height;
    term.dispose();
    box.remove();
    expect(measured).toBeTypeOf("number");
  });

  it("rounds lineHeight up so a row is at least 18 px", () => {
    screenOps.charHeight = 9;
    peek();
    expect(screenOps.options?.lineHeight).toBe(2.001);
  });

  it("sends nothing typed while read-only", () => {
    const client = new QueryClient();
    render(<TerminalPane id="t1" running={true} name="claude" here look="flow" readOnly />, {
      wrapper: ({ children }) => <Fleet><QueryClientProvider client={client}>{children}</QueryClientProvider></Fleet>,
    });
    const socket = FakeSocket.last();
    act(() => socket.open());
    const before = socket.sent.length;
    act(() => screenOps.typed?.("y"));
    expect(socket.sent.length).toBe(before);
    expect(screenOps.options?.disableStdin).toBe(true);
  });

  it("stops taking keys when it turns read-only while open, and takes them again after", () => {
    const client = new QueryClient();
    const pane = (readOnly: boolean) => (
      <Fleet><QueryClientProvider client={client}>
        <TerminalPane id="t1" running={true} name="claude" here look="flow" readOnly={readOnly} />
      </QueryClientProvider></Fleet>
    );
    const view = render(pane(false));
    const socket = FakeSocket.last();
    act(() => socket.open());
    view.rerender(pane(true));
    const before = socket.sent.length;
    act(() => screenOps.typed?.("y"));
    expect(socket.sent.length).toBe(before);
    expect(screenOps.term && (screenOps.term as unknown as { options: Record<string, unknown> }).options.disableStdin).toBe(true);
    view.rerender(pane(false));
    act(() => screenOps.typed?.("y"));
    expect(socket.sent.length).toBe(before + 1);
    expect((screenOps.term as unknown as { options: Record<string, unknown> }).options.disableStdin).toBe(false);
  });

  it("takes no dropped file while read-only, and says why", () => {
    const fetch = vi.fn();
    vi.stubGlobal("fetch", fetch);
    const client = new QueryClient();
    render(<TerminalPane id="t1" running={true} name="claude" here look="flow" readOnly />, {
      wrapper: ({ children }) => <Fleet><QueryClientProvider client={client}>{children}</QueryClientProvider></Fleet>,
    });
    act(() => FakeSocket.last().open());
    const list = [new File(["png"], "shot.png", { type: "image/png" })];
    const transfer = { types: ["Files"], files: list, items: list.map(() => ({ kind: "file" })) };
    const pane = screen.getByTestId("terminal-pane");
    fireEvent.dragEnter(pane, { dataTransfer: transfer });
    expect(screen.getByText("This terminal is read-only while the gate runs")).toBeTruthy();
    const drop = new Event("drop", { bubbles: true, cancelable: true });
    Object.assign(drop, { dataTransfer: transfer });
    pane.dispatchEvent(drop);
    expect(drop.defaultPrevented).toBe(true);
    expect(fetch).not.toHaveBeenCalled();
  });
});

describe("the last screen of a session that ends while it is watched", () => {
  const SINCE = Date.now();
  const WEEK = 7 * 24 * 60 * 60 * 1000;
  const until = new Intl.DateTimeFormat("en-GB", { weekday: "short", day: "numeric", month: "short", hour: "2-digit", minute: "2-digit", hourCycle: "h23" }).format(SINCE + WEEK);
  const RUN = "o__r__7__1";
  const space = () => workspace(ME, "w1", "auth-fix");
  const talked = (state: "idle" | "failed", conversation = "c1", run?: string) => {
    const record = session(ME, "s1", "w1", "t1", state, { model: "opus", version: state === "idle" ? 1 : 3 });
    return { ...record, body: { ...record.body, since: SINCE, conversation, ...(run && { run }) } } as AnyRecord;
  };
  const live = terminal(ME, "t1", "w1", "running");
  const closed = terminal(ME, "t1", "w1", "running", { deleted: true, version: 2 });
  const KEPT = { name: "auth-fix", workspace: "auth-fix" };
  interface Shown {
    records: AnyRecord[];
    kept?: typeof KEPT;
    look?: "flow";
    online?: string[];
    readOnly?: boolean;
    factory?: Record<string, FactoryStatus>;
    finding?: number;
    running?: boolean;
    resumeOnRow?: boolean;
  }
  const page = ({ records, kept, look, resumeOnRow, online = [ME], readOnly, factory, finding, running = !records.includes(closed) }: Shown, client: QueryClient) => {
    const state = { ...emptyState, synced: true, records, ...(factory && { factory }) };
    return withFleet(
      <QueryClientProvider client={client}>
        <TerminalPane id="t1" running={running} name="opus" here look={look} resumeOnRow={resumeOnRow} kept={kept} readOnly={readOnly} finding={finding} />
      </QueryClientProvider>,
      { state, sent: state, machines: fleet(records, settings(), {}, online) },
    );
  };
  const watch = (extra: Partial<Shown> = {}) => {
    const client = new QueryClient();
    const view = render(page({ records: [space(), live, talked("idle")], ...extra }, client));
    const socket = FakeSocket.last();
    act(() => socket.open());
    act(() => socket.deliver(bytes("the gate passed")));
    const show = (next: Shown) => view.rerender(page({ ...extra, ...next }, client));
    return { view, socket, show };
  };
  const ended = { records: [space(), closed, talked("failed")], kept: KEPT };
  const bar = () => within(screen.getByTestId("kept-bar"));

  it("keeps what the terminal had painted, with the settled page's words and Resume in a bar under it", () => {
    const { socket, show } = watch();
    const term = screenOps.term;
    show(ended);
    act(() => socket.end(1000));
    expect(screenOps.term).toBe(term);
    expect(screenOps.disposed).toBe(0);
    expect(screenOps.ops.filter((op) => !op.startsWith("write:\x1b"))).toEqual(["reset", "write:the gate passed"]);
    expect(bar().getByText(`Ended. You can resume it until ${until}.`)).toBeTruthy();
    expect((bar().getByRole("button", { name: "Resume" }) as HTMLButtonElement).disabled).toBe(false);
    expect(screen.queryByRole("button", { name: "Clear" })).toBeNull();
  });

  it("takes no input, and leaves its keys to scrolling, copying and the browser", () => {
    const { socket, show } = watch();
    show(ended);
    const sent = socket.sent.length;
    act(() => screenOps.typed?.("rm -rf"));
    expect(socket.sent).toHaveLength(sent);
    expect((screenOps.term as unknown as { options: Record<string, unknown> }).options.disableStdin).toBe(true);
    const key = (init: KeyboardEventInit) => screenOps.key!(new KeyboardEvent("keydown", init));
    expect(key({ key: "PageUp", shiftKey: true })).toBe(true);
    expect(key({ key: "PageUp" })).toBe(false);
    expect(key({ key: "c", ctrlKey: true })).toBe(false);
    expect(screenOps.wheel!(new WheelEvent("wheel"))).toBe(true);
    expect(screenOps.ops.at(-1)).toContain("\x1b[?1000l");
    expect(screen.queryByRole("button", { name: "Esc" })).toBeNull();
  });

  it("opens no socket again, whatever way the old one closes, and never retries", () => {
    const { socket, show } = watch();
    show(ended);
    act(() => socket.end(1006));
    act(() => vi.advanceTimersByTime(120_000));
    expect(FakeSocket.all).toHaveLength(1);
    expect(screen.queryByText(/reconnect/i)).toBeNull();
  });

  it("drops a retry it was waiting on when it ended", () => {
    const { socket, show } = watch();
    act(() => socket.end(1006));
    show(ended);
    act(() => vi.advanceTimersByTime(120_000));
    expect(FakeSocket.all).toHaveLength(1);
  });

  it.each([1000, 1006, 1011])("does not retry on close code %i while the board still lists its terminal as running", (code) => {
    const { socket, show } = watch();
    show({ ...ended, running: true });
    act(() => socket.end(code));
    act(() => vi.advanceTimersByTime(120_000));
    expect(FakeSocket.all).toHaveLength(1);
  });

  it("drops a waiting retry while the board still lists its terminal as running", () => {
    const { socket, show } = watch();
    act(() => socket.end(1006));
    show({ ...ended, running: true });
    act(() => vi.advanceTimersByTime(120_000));
    expect(FakeSocket.all).toHaveLength(1);
  });

  const reconnecting = () => {
    const shown = watch();
    act(() => shown.socket.end(1006));
    act(() => vi.advanceTimersByTime(120_000));
    expect(FakeSocket.all).toHaveLength(2);
    return { ...shown, second: FakeSocket.last() };
  };

  it("closes a socket that was still connecting when it ended", () => {
    const { show, second } = reconnecting();
    show(ended);
    expect(second.live).toBe(false);
  });

  it("keeps its last screen when a reconnected socket's first bytes come after it ended", () => {
    const { show, second } = reconnecting();
    act(() => second.open());
    show(ended);
    act(() => second.deliver(bytes("")));
    expect(screenOps.ops.filter((op) => op === "reset")).toHaveLength(1);
  });

  it("opens the find bar over the last screen", () => {
    const { show } = watch();
    show({ ...ended, finding: 1 });
    expect(screen.getByRole("button", { name: "Close find" })).toBeTruthy();
    expect(screenOps.disposed).toBe(0);
  });

  it("is freed when its page is left", () => {
    const { view, show } = watch();
    show(ended);
    view.unmount();
    expect(screenOps.disposed).toBe(1);
  });

  it("takes input on a new socket when its terminal turns out to be live", () => {
    const { socket, show } = watch();
    show(ended);
    act(() => socket.end(1000));
    show({ records: [space(), live, talked("idle")] });
    expect(FakeSocket.all).toHaveLength(2);
    expect(screen.queryByTestId("kept-bar")).toBeNull();
    expect((screenOps.term as unknown as { options: Record<string, unknown> }).options.disableStdin).toBe(false);
    expect(screenOps.key!(new KeyboardEvent("keydown", { key: "a" }))).toBe(true);
    const again = FakeSocket.last();
    act(() => again.open());
    const sent = again.sent.length;
    act(() => screenOps.typed?.("ls"));
    expect(again.sent).toHaveLength(sent + 1);
  });

  it("opens no socket when what it kept is let go and its terminal is still gone", () => {
    const { socket, show } = watch();
    show(ended);
    act(() => socket.end(1000));
    show({ records: [space(), closed] });
    expect(FakeSocket.all).toHaveLength(1);
  });

  it.each([undefined, "flow"] as const)("keeps its size, so its lines do not wrap again, when the page is resized (look %s)", (look) => {
    let resize = () => {};
    vi.stubGlobal(
      "ResizeObserver",
      class {
        constructor(callback: () => void) {
          resize = callback;
        }
        observe() {}
        disconnect() {}
      },
    );
    const { show } = watch({ look });
    show(ended);
    const sized = screenOps.sized.length;
    const resized = vi.spyOn(screenOps.term as unknown as { resize: () => void }, "resize");
    screenOps.proposed = { cols: 41, rows: 9 };
    act(() => resize());
    expect(screenOps.sized).toHaveLength(sized);
    expect(resized).not.toHaveBeenCalled();
  });

  it("keeps Resume off until its state is ended, and while its machine is unreachable", () => {
    const { show } = watch();
    show({ records: [space(), closed, talked("idle")], kept: KEPT });
    expect(bar().queryByText(/^Ended/)).toBeNull();
    expect((bar().getByRole("button", { name: "Resume" }) as HTMLButtonElement).disabled).toBe(true);
    show({ ...ended, online: [] });
    expect((bar().getByRole("button", { name: "Resume" }) as HTMLButtonElement).disabled).toBe(true);
    expect(bar().getByRole("button", { name: "Resume" }).title).toBe("Its machine is unreachable");
  });

  it("keeps the last screen above the bar through Resuming… and a refusal, which offers Forget", async () => {
    vi.useRealTimers();
    let answer: (r: Response) => void = () => {};
    fakeDaemon({}, new Promise<Response>((resolve) => (answer = resolve)));
    const at = (next: Shown) => page(next, new QueryClient());
    let show: (next: Shown) => void = () => {};
    function Page() {
      const [next, setNext] = useState<Shown>({ records: [space(), live, talked("idle")] });
      useEffect(() => {
        show = setNext;
      }, []);
      return at(next);
    }
    await renderApp(<Page />);
    act(() => FakeSocket.last().open());
    act(() => FakeSocket.last().deliver(bytes("the gate passed")));
    act(() => show(ended));
    const ops = [...screenOps.ops];
    fireEvent.click(bar().getByRole("button", { name: "Resume" }));
    expect(((await bar().findByRole("button", { name: "Resuming…" })) as HTMLButtonElement).disabled).toBe(true);
    await act(async () => answer(json(409, { error: "The branch auth-fix is checked out in another worktree" })));
    expect((await bar().findByRole("alert")).textContent).toContain("The branch auth-fix is checked out in another worktree");
    expect(bar().getByRole("button", { name: "Forget" })).toBeTruthy();
    expect(screenOps.ops).toEqual(ops);
    expect(screenOps.disposed).toBe(0);
  });

  it("reads Ended. with no Resume for a session with no conversation", () => {
    const { show } = watch();
    show({ records: [space(), closed, talked("failed", "")], kept: KEPT });
    expect(bar().getByText("Ended.")).toBeTruthy();
    expect(bar().queryByRole("button")).toBeNull();
  });

  it("names the session and its workspace on the page, and leaves that to the row in the peek", () => {
    const { show, view } = watch();
    show(ended);
    expect(bar().getAllByText("auth-fix")).toHaveLength(2);
    view.unmount();
    const peeked = watch({ look: "flow" });
    peeked.show(ended);
    expect(bar().queryByText("auth-fix")).toBeNull();
    expect(bar().getByRole("button", { name: "Resume" })).toBeTruthy();
  });

  it("leaves Resume and its refusal to the row that has them, and still offers Forget", async () => {
    vi.useRealTimers();
    fakeDaemon({}, json(409, { error: "The branch auth-fix is checked out in another worktree" }));
    let show: (next: Shown) => void = () => {};
    const client = new QueryClient();
    function Page() {
      const [next, setNext] = useState<Shown>({ records: [space(), live, talked("idle")], look: "flow" });
      useEffect(() => {
        show = setNext;
      }, []);
      return page(next, client);
    }
    await renderApp(<Page />);
    act(() => FakeSocket.last().open());
    act(() => show({ ...ended, look: "flow" }));
    fireEvent.click(bar().getByRole("button", { name: "Resume" }));
    await bar().findByRole("alert");
    act(() => show({ ...ended, look: "flow", resumeOnRow: true }));
    expect(bar().getByText(/^Ended\. You can resume it until /)).toBeTruthy();
    expect(bar().queryByRole("button", { name: "Resume" })).toBeNull();
    expect(bar().queryByRole("alert")).toBeNull();
    expect(bar().getByRole("button", { name: "Forget" })).toBeTruthy();
    expect(bar().getByRole("button", { name: "Forget" }).className).toContain("text-(--flow-term-text)");
    expect(bar().getByRole("button", { name: "Forget" }).className).not.toContain("neutral");
  });

  it("keeps a stuck run's build session on its own page", () => {
    const held = heldUp({ run: RUN, kind: "stuck", reason: "gate red three times", sessions: ["s1"], approved_at: "2026-12-01T00:00:00Z" });
    const { show } = watch({ records: [space(), live, talked("idle", "c1", RUN)] });
    show({ records: [space(), closed, talked("failed", "c1", RUN)], kept: KEPT, factory: { p1: { ...factoryStatus("p1", {}).p1, held_up: [held] } } });
    expect(screen.getByText("gate red three times")).toBeTruthy();
    expect(screen.queryByTestId("kept-bar")).toBeNull();
    expect(screenOps.disposed).toBe(1);
  });

  it("keeps the last screen of a build session whose run is not stuck, which resumes through its run", () => {
    const { show } = watch({ records: [space(), live, talked("idle", "c1", RUN)] });
    show({ records: [space(), closed, talked("failed", "c1", RUN)], kept: KEPT });
    expect(bar().getByText("Ended.")).toBeTruthy();
    expect(bar().queryByRole("button")).toBeNull();
    expect(screenOps.disposed).toBe(0);
  });

  it("shows the settled page, with no terminal, when it was not being watched", () => {
    render(page({ records: ended.records }, new QueryClient()));
    expect(FakeSocket.all).toHaveLength(0);
    expect(screen.queryByTestId("kept-bar")).toBeNull();
    expect(screen.getByRole("heading", { name: "auth-fix" })).toBeTruthy();
  });
});

describe("TerminalPane of a settled session", () => {
  const DAY = 24 * 60 * 60 * 1000;
  const talked = (state: "idle" | "failed" | "finished", since: number, extra: { name?: string; conversation?: string; deleted?: boolean } = {}): AnyRecord => ({
    kind: "session",
    owner: "me",
    version: state === "idle" ? 1 : 3,
    deleted: extra.deleted ?? false,
    body: { id: "s1", workspace: "w1", terminal: "t1", model: "opus", state, name: extra.name ?? null, since, conversation: extra.conversation ?? "c1" },
  });
  const space = (deleted = false) => workspace("me", "w1", "auth-fix", { deleted });
  const closed = terminal("me", "t1", "w1", "running", { deleted: true, version: 2 });
  const pane = (records: AnyRecord[], { now, look }: { now?: number; look?: "flow" } = {}) => {
    const client = new QueryClient();
    const state = { ...emptyState, synced: true, records };
    return withFleet(
      <QueryClientProvider client={client}>
        <TerminalPane id="t1" running={false} name="opus" here look={look} />
      </QueryClientProvider>,
      { state, sent: state, ...(now === undefined ? {} : { now }) },
    );
  };

  it("shows the workspace's name and the workspace in place of the terminal from the moment its terminal record is deleted, then Ended. once its state is", () => {
    const { rerender } = render(pane([space(), closed, talked("idle", Date.now() - 8 * DAY)]));
    const shown = screen.getByTestId("terminal-pane");
    expect(within(shown).getByRole("heading", { name: "auth-fix" })).toBeTruthy();
    expect(within(shown).getByText("auth-fix", { selector: "p" })).toBeTruthy();
    expect(within(shown).queryByText(/^Ended\./)).toBeNull();
    expect(FakeSocket.all).toHaveLength(0);
    rerender(pane([space(), closed, talked("failed", Date.now())]));
    expect(within(screen.getByTestId("terminal-pane")).getByText(/^Ended\. You can resume it until /)).toBeTruthy();
    expect(FakeSocket.all).toHaveLength(0);
  });

  it("puts the keyboard on Resume when it takes the place of a terminal, or once its session has ended, though not in the Flow peek", () => {
    const records = [space(), closed, talked("failed", Date.now())];
    const { unmount, rerender } = render(pane([space(), closed, talked("idle", Date.now())]));
    expect(document.activeElement).toBe(document.body);
    rerender(pane(records));
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Resume" }));
    unmount();
    render(pane(records, { look: "flow" }));
    expect(document.activeElement).toBe(document.body);
  });

  it("names a renamed session by its rename, and its archived workspace by the deleted record's name", () => {
    render(pane([space(true), closed, talked("finished", Date.now() - DAY, { name: "login bug" })]));
    const shown = screen.getByTestId("terminal-pane");
    expect(within(shown).getByRole("heading", { name: "login bug" })).toBeTruthy();
    expect(within(shown).getByText("auth-fix", { selector: "p" })).toBeTruthy();
    expect(within(shown).getByText(/^Ended\. You can resume it until /)).toBeTruthy();
  });

  it("reads the fleet's clock to decide whether its 7 days have run out", () => {
    const since = Date.now() - 8 * DAY;
    render(pane([space(), closed, talked("failed", since)], { now: since + DAY }));
    const shown = screen.getByTestId("terminal-pane");
    expect(within(shown).getByRole("heading", { name: "auth-fix" })).toBeTruthy();
    expect(within(shown).getByText(/^Ended\. You can resume it until /)).toBeTruthy();
    expect(FakeSocket.all).toHaveLength(0);
  });

  it("reads in the Flow look's terminal colours in the Flow peek, and in the neutral ones elsewhere", () => {
    const records = [space(), closed, talked("failed", Date.now())];
    const { unmount } = render(pane(records, { look: "flow" }));
    expect(screen.getByRole("heading", { name: "auth-fix" }).className).toContain("text-(--flow-term-text)");
    expect(screen.getByText("auth-fix", { selector: "p" }).className).toContain("text-(--flow-term-dim)");
    expect(screen.getByText(/^Ended\. You can resume it until /).className).toContain("text-(--flow-term-dim)");
    expect(screen.getByRole("heading", { name: "auth-fix" }).className).not.toContain("neutral");
    unmount();
    render(pane(records));
    expect(screen.getByRole("heading", { name: "auth-fix" }).className).toContain("text-neutral-100");
    expect(screen.getByText(/^Ended\. You can resume it until /).className).not.toContain("--flow");
  });

  it.each([
    ["has expired", talked("failed", Date.now() - 7 * DAY)],
    ["is deleted", talked("failed", Date.now(), { deleted: true })],
    ["has no conversation", talked("failed", Date.now(), { conversation: "" })],
  ])("shows the closed terminal as today when its session %s", (_, session) => {
    render(pane([space(), closed, session]));
    expect(screen.queryByRole("heading", { name: "auth-fix" })).toBeNull();
    expect(screen.queryByText(/^Ended\./)).toBeNull();
    expect(FakeSocket.all).toHaveLength(1);
  });
});

describe("Resume on a settled session's page", () => {
  const DAY = 24 * 60 * 60 * 1000;
  const until = (since: number) =>
    new Intl.DateTimeFormat("en-GB", { weekday: "short", day: "numeric", month: "short", hour: "2-digit", minute: "2-digit", hourCycle: "h23" }).format(since + 7 * DAY);
  const talked = (state: "idle" | "failed", since: number): AnyRecord => ({
    kind: "session",
    owner: ME,
    version: state === "idle" ? 1 : 3,
    deleted: false,
    body: { id: "s1", workspace: "w1", terminal: "t1", model: "opus", state, name: null, since, conversation: "c1" },
  });
  const closed = terminal(ME, "t1", "w1", "running", { deleted: true, version: 2 });
  const live = terminal(ME, "t2", "w1", "running");
  const records = (state: "idle" | "failed" = "failed", since = Date.now() - DAY, extra: AnyRecord[] = []) => [workspace(ME, "w1", "auth-fix"), closed, talked(state, since), ...extra];
  const page = (all: AnyRecord[], online = [ME], lostAt?: number) => {
    const state = { ...emptyState, synced: true, records: all };
    return renderApp(withFleet(<TerminalPane id="t1" running={false} name="opus" here />, { state, sent: state, machines: fleet(all, settings(), {}, online), ...(lostAt === undefined ? {} : { link: { tries: 1, lostAt, retry: () => {} }, stale: true }) }), "/terminals/t1");
  };

  beforeEach(() => vi.useRealTimers());

  it("says until when it can be resumed and offers Resume once its state is ended", async () => {
    const since = Date.now() - DAY;
    await page(records("failed", since));
    expect(screen.getByText(`Ended. You can resume it until ${until(since)}.`)).toBeTruthy();
    expect((screen.getByRole("button", { name: "Resume" }) as HTMLButtonElement).disabled).toBe(false);
    expect(screen.getByRole("button", { name: "Resume" }).className.split(" ")).toEqual(expect.arrayContaining(["pointer-coarse:min-h-10", "pointer-coarse:px-5"]));
  });

  it("keeps Resume off until the state is ended, and while its owner is unreachable", async () => {
    const { unmount } = await page(records("idle"));
    expect((screen.getByRole("button", { name: "Resume" }) as HTMLButtonElement).disabled).toBe(true);
    unmount();
    await page(records("failed"), []);
    expect((screen.getByRole("button", { name: "Resume" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("keeps Resume off while this page has lost its daemon, as the banner says", async () => {
    await page(records("failed"), [ME], Date.now());
    expect((screen.getByRole("button", { name: "Resume" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("asks the owner to unsettle it, says Resuming… meanwhile, and opens the new terminal at its own URL", async () => {
    let answer: (r: Response) => void = () => {};
    const { calls } = fakeDaemon({}, new Promise<Response>((resolve) => (answer = resolve)));
    const { router } = await page(records());
    fireEvent.click(screen.getByRole("button", { name: "Resume" }));
    const pending = await screen.findByRole("button", { name: "Resuming…" });
    expect((pending as HTMLButtonElement).disabled).toBe(true);
    expect(calls).toEqual([{ url: "/api/sessions/s1/unsettle", method: "POST", body: undefined }]);
    await act(async () => answer(json(200, { terminal: "t9" })));
    await vi.waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t9"));
  });

  it.each([
    [409, "The branch auth-fix is checked out in another worktree"],
    [410, "The conversation is gone"],
    [500, "could not read the transcript"],
    [503, "machine-2 is not answering"],
  ])("shows the reason of a %i and stays on the page", async (status, reason) => {
    fakeDaemon({}, json(status, { error: reason }));
    const { router } = await page(records());
    fireEvent.click(screen.getByRole("button", { name: "Resume" }));
    expect((await screen.findByRole("alert")).textContent).toContain(reason);
    expect(router.state.location.pathname).toBe("/terminals/t1");
    expect(screen.getByRole("button", { name: "Resume" })).toBeTruthy();
  });

  it("leaves the page on a 404 as a closed terminal does, for the workspace's next terminal", async () => {
    fakeDaemon({}, json(404, { error: "no resumable session s1 on this machine" }));
    const { router } = await page(records("failed", Date.now() - DAY, [live]));
    fireEvent.click(screen.getByRole("button", { name: "Resume" }));
    await vi.waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t2"));
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("leaves the page on a 404 for the start when its workspace has no other terminal", async () => {
    fakeDaemon({}, json(404, { error: "no resumable session s1 on this machine" }));
    const { router } = await page(records());
    fireEvent.click(screen.getByRole("button", { name: "Resume" }));
    await vi.waitFor(() => expect(router.state.location.pathname).toBe("/"));
  });

  describe("forget", () => {
    const branchGone = "The workspace's branch fm-jump-arch is gone";
    const refusedThen = (forget: Reply) => {
      const forgets: string[] = [];
      fakeDaemon({
        "POST /api/sessions/:id/unsettle": () => json(409, { error: branchGone }),
        "POST /api/sessions/:id/forget": (init, url) => {
          forgets.push(`${init.method} ${url} ${String(init.body)}`);
          return forget(init, url);
        },
      });
      return forgets;
    };
    const refuse = async () => {
      fireEvent.click(screen.getByRole("button", { name: "Resume" }));
      await screen.findByRole("button", { name: "Forget" });
    };
    const confirm = async () => {
      await refuse();
      fireEvent.click(screen.getByRole("button", { name: "Forget" }));
      return screen.findByRole("dialog");
    };

    it("offers Forget under the reason of a 409 from Resume", async () => {
      refusedThen(() => new Response(null, { status: 204 }));
      await page(records());
      expect(screen.queryByRole("button", { name: "Forget" })).toBeNull();
      await refuse();
      const alert = screen.getByRole("alert");
      expect(alert.textContent).toBe(branchGone);
      const forget = screen.getByRole("button", { name: "Forget" });
      expect(alert.compareDocumentPosition(forget) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    });

    it.each([410, 500, 503])("offers no Forget after a %i from Resume", async (status) => {
      fakeDaemon({}, json(status, { error: "not now" }));
      await page(records());
      fireEvent.click(screen.getByRole("button", { name: "Resume" }));
      expect((await screen.findByRole("alert")).textContent).toContain("not now");
      expect(screen.queryByRole("button", { name: "Forget" })).toBeNull();
    });

    it("asks first, with Cancel taking the keyboard", async () => {
      refusedThen(() => new Response(null, { status: 204 }));
      await page(records());
      const dialog = await confirm();
      expect(within(dialog).getByRole("heading", { name: "Forget auth-fix?" })).toBeTruthy();
      expect(within(dialog).getByText("Foundry stops listing it, and Resume can no longer open it. Claude Code keeps its transcript.")).toBeTruthy();
      expect(within(dialog).getAllByRole("button").map((b) => b.textContent)).toEqual(["Cancel", "Forget"]);
      await vi.waitFor(() => expect(document.activeElement).toBe(within(dialog).getByRole("button", { name: "Cancel" })));
    });

    it("keeps a gate session's page with Resume, and says its transcript stays", async () => {
      refusedThen(() => new Response(null, { status: 204 }));
      const gate = { run: "original-solutions__foundry__3001__1", k: 1, part: "criteria", head: "a".repeat(40) };
      await page(records().map((r) => (r.kind === "session" ? ({ ...r, body: { ...r.body, gate } } as AnyRecord) : r)));
      expect((screen.getByRole("button", { name: "Resume" }) as HTMLButtonElement).disabled).toBe(false);
      expect((await confirm()).textContent).toContain("Claude Code keeps its transcript.");
    });

    it("says a review session's transcript goes with it", async () => {
      refusedThen(() => new Response(null, { status: 204 }));
      const review = { round: 1, persona: "security", head: "a".repeat(40) };
      await page(records().map((r) => (r.kind === "session" ? ({ ...r, body: { ...r.body, review } } as AnyRecord) : r)));
      expect(within(await confirm()).getByText("Foundry stops listing it, and Resume can no longer open it. Its transcript is deleted.")).toBeTruthy();
    });

    it.each([
      ["claude", "Claude Code"],
      ["codex", "Codex"],
      ["antigravity", "Antigravity"],
      ["grok", "Grok"],
      ["newagent", "newagent"],
    ])("says whose transcript stays when the session's provider is %s", async (provider, agent) => {
      refusedThen(() => new Response(null, { status: 204 }));
      await page(records().map((r) => (r.kind === "session" ? ({ ...r, body: { ...r.body, provider } } as AnyRecord) : r)));
      expect(within(await confirm()).getByText(`Foundry stops listing it, and Resume can no longer open it. ${agent} keeps its transcript.`)).toBeTruthy();
    });

    it("sends nothing on Cancel, Escape or a click outside", async () => {
      const forgets = refusedThen(() => new Response(null, { status: 204 }));
      await page(records());
      fireEvent.click(within(await confirm()).getByRole("button", { name: "Cancel" }));
      await vi.waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      fireEvent.click(screen.getByRole("button", { name: "Forget" }));
      fireEvent.keyDown(await screen.findByRole("dialog"), { key: "Escape" });
      await vi.waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      fireEvent.click(screen.getByRole("button", { name: "Forget" }));
      await screen.findByRole("dialog");
      const overlay = document.querySelector(".fixed.inset-0") as HTMLElement;
      fireEvent.pointerDown(overlay);
      fireEvent.pointerUp(overlay);
      fireEvent.click(overlay);
      await vi.waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      expect(forgets).toEqual([]);
    });

    it("says Forgetting… with both buttons off while it runs, and sends it once for a double press", async () => {
      let answer: (r: Response) => void = () => {};
      const forgets = refusedThen(() => new Promise<Response>((resolve) => (answer = resolve)));
      await page(records());
      const dialog = await confirm();
      const forget = within(dialog).getByRole("button", { name: "Forget" });
      fireEvent.click(forget);
      fireEvent.click(forget);
      const pending = await within(dialog).findByRole("button", { name: "Forgetting…" });
      expect((pending as HTMLButtonElement).disabled).toBe(true);
      expect((within(dialog).getByRole("button", { name: "Cancel" }) as HTMLButtonElement).disabled).toBe(true);
      expect(forgets).toEqual(["POST /api/sessions/s1/forget undefined"]);
      await act(async () => answer(new Response(null, { status: 204 })));
    });

    it("leaves the page on a 204 as Resume's 404 does, for the workspace's next terminal", async () => {
      refusedThen(() => new Response(null, { status: 204 }));
      const { router } = await page(records("failed", Date.now() - DAY, [live]));
      fireEvent.click(within(await confirm()).getByRole("button", { name: "Forget" }));
      await vi.waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t2"));
    });

    it("leaves the page on a 404 for the start when its workspace has no other terminal", async () => {
      refusedThen(() => json(404, { error: "no resumable session s1 on this machine" }));
      const { router } = await page(records());
      fireEvent.click(within(await confirm()).getByRole("button", { name: "Forget" }));
      await vi.waitFor(() => expect(router.state.location.pathname).toBe("/"));
    });

    it("closes the confirm on any other refusal and shows its reason in place of Resume's, keeping Forget", async () => {
      refusedThen(() => json(503, { error: "machine-2 is not answering" }));
      const { router } = await page(records());
      fireEvent.click(within(await confirm()).getByRole("button", { name: "Forget" }));
      await vi.waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      expect(screen.getByRole("alert").textContent).toBe("machine-2 is not answering");
      expect(screen.getByRole("button", { name: "Forget" })).toBeTruthy();
      expect(router.state.location.pathname).toBe("/terminals/t1");
    });

    it("sends the forget again when it is asked again after a refusal", async () => {
      const forgets = refusedThen(() => json(503, { error: "machine-2 is not answering" }));
      await page(records());
      fireEvent.click(within(await confirm()).getByRole("button", { name: "Forget" }));
      await vi.waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      fireEvent.click(screen.getByRole("button", { name: "Forget" }));
      fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Forget" }));
      await vi.waitFor(() => expect(forgets).toHaveLength(2));
    });

    it("shows Resume's reason again once Resume is pressed after a refused forget", async () => {
      refusedThen(() => json(503, { error: "machine-2 is not answering" }));
      await page(records());
      fireEvent.click(within(await confirm()).getByRole("button", { name: "Forget" }));
      await vi.waitFor(() => expect(screen.getByRole("alert").textContent).toBe("machine-2 is not answering"));
      fireEvent.click(screen.getByRole("button", { name: "Resume" }));
      await vi.waitFor(() => expect(screen.getByRole("alert").textContent).toBe(branchGone));
    });

    it("stays open on Escape while the forget runs", async () => {
      let answer: (r: Response) => void = () => {};
      refusedThen(() => new Promise<Response>((resolve) => (answer = resolve)));
      await page(records());
      const dialog = await confirm();
      fireEvent.click(within(dialog).getByRole("button", { name: "Forget" }));
      await within(dialog).findByRole("button", { name: "Forgetting…" });
      fireEvent.keyDown(dialog, { key: "Escape" });
      expect(screen.getByRole("dialog")).toBeTruthy();
      await act(async () => answer(json(503, { error: "machine-2 is not answering" })));
      await vi.waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    });
  });
});

describe("an open terminal while the fleet changes", () => {
  type Shown = { version: number; now: number; glyph: Glyph; onFindClose: () => void; onFile: (path: string) => void; onEnded: () => void };
  const callbacks = () => ({ onFindClose: vi.fn(), onFile: vi.fn(), onEnded: vi.fn() });
  const open = async () => {
    vi.useRealTimers();
    const patch = "@@ -1 +1 @@\n-a\n+b";
    fakeDaemon({
      "POST /api/workspaces/w1/changes": () =>
        json(200, { base: "main", commits: [], files: [{ path: "src/version.ts", from: null, status: "modified", added: 1, removed: 1, uncommitted: true, patch }] }),
    });
    const first = callbacks();
    let current: Shown = { version: 1, now: Date.now(), glyph: "ready", ...first };
    const listeners = new Set<() => void>();
    const subscribe = (listener: () => void) => {
      listeners.add(listener);
      return () => void listeners.delete(listener);
    };
    const show = (over: Partial<Shown>) =>
      act(() => {
        current = { ...current, ...over };
        listeners.forEach((listener) => listener());
      });
    function Stage() {
      const shown = useSyncExternalStore(subscribe, () => current);
      const records = [workspace(ME, "w1", "auth-fix"), terminal(ME, "t1", "w1", "running"), workspace(OTHER, "w2", `other-${shown.version}`, { version: shown.version })];
      const state = { ...emptyState, synced: true, records };
      return withFleet(
        <TerminalActions onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
          <TerminalPane id="t1" running name="opus" glyph={shown.glyph} here changesOf="w1" finding={1} onFindClose={shown.onFindClose} onFile={shown.onFile} onEnded={shown.onEnded} />
        </TerminalActions>,
        { state, sent: state, machines: fleet(records, settings(), {}, [ME, OTHER]), now: shown.now },
      );
    }
    await renderApp(<Stage />, "/terminals/t1");
    act(() => FakeSocket.last().open());
    const next = callbacks();
    const changeFleet = () => show({ version: 2, now: Date.now() + 60_000, ...next });
    return { first, next, changeFleet, show };
  };

  it("is not drawn again for another machine's record, a later time or new callbacks, and is for its own glyph", async () => {
    const { first, next, changeFleet, show } = await open();
    const before = drawn.keyBars;
    expect(before).toBeGreaterThan(0);

    changeFleet();
    expect(drawn.keyBars).toBe(before);

    show({ glyph: "working" });
    expect(drawn.keyBars).toBeGreaterThan(before);

    screenOps.rows = ["● Update(src/version.ts)"];
    const [link] = (await new Promise<ILink[] | undefined>((done) => screenOps.provider!.provideLinks(1, done)))!;
    act(() => link.activate({ metaKey: true } as MouseEvent, link.text));
    expect(next.onFile).toHaveBeenCalledExactlyOnceWith("src/version.ts");
    expect(first.onFile).not.toHaveBeenCalled();
  });

  it("closes the find bar and says it ended through the callbacks it was given last", async () => {
    const { first, next, changeFleet } = await open();
    changeFleet();

    fireEvent.click(screen.getByRole("button", { name: "Close find" }));
    expect(next.onFindClose).toHaveBeenCalledTimes(1);
    expect(first.onFindClose).not.toHaveBeenCalled();

    act(() => FakeSocket.last().end(1000, "exited"));
    expect(next.onEnded).toHaveBeenCalledTimes(1);
    expect(first.onEnded).not.toHaveBeenCalled();
  });
});

describe("an ended shell's footer", () => {
  it("says what its tab says, and keeps Clear beside those words", async () => {
    const records = [workspace(ME, "w1", "auth-fix"), terminal(ME, "t1", "w1", "exited", { exit_code: 1 })];
    const state = { ...emptyState, synced: true, records };
    const machines = fleet(records, settings(), {}, [ME]);
    await renderApp(
      withFleet(
        <TerminalActions onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
          <TerminalPane id="t1" running={false} name="shell" here />
        </TerminalActions>,
        { state, sent: state, machines },
      ),
      "/terminals/t1",
    );
    const socket = FakeSocket.last();
    act(() => socket.open());
    act(() => socket.end(1000, "exited"));
    const said = screen.getByText("Failed · exit 1");
    expect(said.classList.contains("flex-1")).toBe(false);
    expect(said.nextElementSibling?.textContent).toBe("Clear");
    expect(screen.queryByText("Ended")).toBeNull();
  });

  it("is not shown, with no Ended and no Clear, when the pane is told to show no status line", async () => {
    const records = [workspace(ME, "w1", "auth-fix"), terminal(ME, "t1", "w1", "running")];
    const state = { ...emptyState, synced: true, records };
    const machines = fleet(records, settings(), {}, [ME]);
    const onEnded = vi.fn();
    await renderApp(
      withFleet(
        <TerminalActions onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
          <TerminalPane id="t1" running name="shell" here statusLine={false} onEnded={onEnded} />
        </TerminalActions>,
        { state, sent: state, machines },
      ),
      "/terminals/t1",
    );
    const socket = FakeSocket.last();
    act(() => socket.open());
    act(() => socket.end(1000, "exited"));
    expect(onEnded).toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: "Clear" })).toBeNull();
    expect(screen.queryByText("Ended")).toBeNull();
  });

  const quiet = async () => {
    const records = [workspace(ME, "w1", "auth-fix"), terminal(ME, "t1", "w1", "running")];
    const state = { ...emptyState, synced: true, records };
    const machines = fleet(records, settings(), {}, [ME]);
    await renderApp(
      withFleet(
        <TerminalActions onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
          <TerminalPane id="t1" running name="shell" here statusLine={false} />
        </TerminalActions>,
        { state, sent: state, machines },
      ),
      "/terminals/t1",
    );
    const socket = FakeSocket.last();
    act(() => socket.open());
    return socket;
  };

  it("still says the link dropped when the pane is told to show no status line", async () => {
    const socket = await quiet();
    act(() => socket.end(1006));
    expect(screen.getByText("Disconnected; reconnecting")).toBeDefined();
  });

  it("still shows an error close's reason, with no Clear, when the pane is told to show no status line", async () => {
    const socket = await quiet();
    act(() => socket.end(1011, "holder gone"));
    expect(screen.getByText("holder gone")).toBeDefined();
    expect(screen.queryByRole("button", { name: "Clear" })).toBeNull();
  });
});

describe("Resume beside Clear", () => {
  const talked = (state: "working" | "finished", extra: { conversation?: string; since?: number } = {}): AnyRecord => ({
    kind: "session",
    owner: ME,
    version: 3,
    deleted: false,
    body: { id: "s1", workspace: "w1", terminal: "t1", model: "opus", state, name: null, since: extra.since ?? Date.now(), conversation: extra.conversation ?? "c1" },
  });
  const Elsewhere = () => {
    const at = useTerminalActions();
    return <button onClick={() => void at?.resume("s1", "opus")}>Elsewhere</button>;
  };
  const ended = async (session: AnyRecord, beside?: ReactNode) => {
    const records = [workspace(ME, "w1", "auth-fix"), terminal(ME, "t1", "w1", "exited"), session];
    const state = { ...emptyState, synced: true, records };
    const view = await renderApp(
      withFleet(
        <TerminalActions onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
          <TerminalPane id="t1" running={false} name="opus" here />
          {beside}
        </TerminalActions>,
        { state, sent: state, machines: fleet(records, settings(), {}, [ME]) },
      ),
      "/terminals/t1",
    );
    const socket = FakeSocket.last();
    act(() => socket.open());
    act(() => socket.end(1000, "exited"));
    return view;
  };

  it("offers Resume beside Clear on an ended session's terminal that is still there", async () => {
    await ended(talked("finished"));
    expect(screen.getByRole("button", { name: "Clear" })).toBeTruthy();
    expect((screen.getByRole("button", { name: "Resume" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it.each([
    ["has no conversation", talked("finished", { conversation: "" })],
    ["is past its 7 days", talked("finished", { since: Date.now() - 8 * 24 * 60 * 60 * 1000 })],
    ["has not ended", talked("working")],
  ])("offers no Resume when the session %s", async (_, session) => {
    await ended(session);
    expect(screen.getByRole("button", { name: "Clear" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Resume" })).toBeNull();
  });

  it("asks the owner to unsettle it and opens the new terminal at its own URL", async () => {
    vi.useRealTimers();
    const { reads } = fakeDaemon({ "POST /api/sessions/:id/unsettle": () => json(200, { terminal: "t9" }) });
    const { router } = await ended(talked("finished"));
    fireEvent.click(screen.getByRole("button", { name: "Resume" }));
    await vi.waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t9"));
    expect(reads.filter((r) => r.url.endsWith("/unsettle"))).toEqual([{ url: "/api/sessions/s1/unsettle", method: "POST", body: undefined }]);
  });

  it.each(["Resume", "Elsewhere"])("reads Resuming… and sends no second call while a resume started by %s runs", async (started) => {
    vi.useRealTimers();
    const { reads } = fakeDaemon({ "POST /api/sessions/:id/unsettle": () => new Promise<Response>(() => {}) });
    await ended(talked("finished"), <Elsewhere />);
    fireEvent.click(screen.getByRole("button", { name: started }));
    const waiting = await screen.findByRole<HTMLButtonElement>("button", { name: "Resuming…" });
    expect(waiting.disabled).toBe(true);
    fireEvent.click(waiting);
    fireEvent.click(screen.getByRole("button", { name: "Elsewhere" }));
    await act(async () => {});
    expect(reads.filter((r) => r.url.endsWith("/unsettle"))).toHaveLength(1);
  });

  it.each([
    [404, "no resumable session s1 on this machine"],
    [409, "The branch auth-fix is checked out in another worktree"],
  ])("shows the reason of a %i beside Clear and stays on the terminal", async (status, reason) => {
    vi.useRealTimers();
    fakeDaemon({ "POST /api/sessions/:id/unsettle": () => json(status, { error: reason }) });
    const { router } = await ended(talked("finished"));
    fireEvent.click(screen.getByRole("button", { name: "Resume" }));
    expect((await screen.findByRole("alert")).textContent).toContain(reason);
    expect(router.state.location.pathname).toBe("/terminals/t1");
    expect(screen.getByRole("button", { name: "Clear" })).toBeTruthy();
  });
});

describe("Resume as a button in plain sight (#3018)", () => {
  const ended: AnyRecord = {
    kind: "session",
    owner: ME,
    version: 3,
    deleted: false,
    body: { id: "s1", workspace: "w1", terminal: "t1", model: "opus", state: "finished", name: null, since: Date.now(), conversation: "c1" },
  };
  const show = async (at: { look?: "flow"; resumeOnRow?: boolean } = {}, closed = false) => {
    const records = [workspace(ME, "w1", "auth-fix"), closed ? terminal(ME, "t1", "w1", "running", { deleted: true, version: 2 }) : terminal(ME, "t1", "w1", "exited"), ended];
    const state = { ...emptyState, synced: true, records };
    await renderApp(
      withFleet(
        <TerminalActions onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
          <TerminalPane id="t1" running={false} name="opus" here {...at} />
        </TerminalActions>,
        { state, sent: state, machines: fleet(records, settings(), {}, [ME]) },
      ),
      "/terminals/t1",
    );
    if (closed) return;
    const socket = FakeSocket.last();
    act(() => socket.open());
    act(() => socket.end(1000, "exited"));
  };

  it("has a button's look in the page's status line, and comes before Clear", async () => {
    await show();
    const resume = screen.getByRole("button", { name: "Resume" });
    const look = resume.className.split(" ");
    expect(look).toEqual(expect.arrayContaining(["rounded", "border", "border-neutral-600"]));
    expect(look).not.toContain("underline");
    expect(resume.nextElementSibling).toBe(screen.getByRole("button", { name: "Clear" }));
  });

  it("is left out of the peek's status line, whose row has it", async () => {
    await show({ look: "flow", resumeOnRow: true });
    expect(screen.getByRole("button", { name: "Clear" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Resume" })).toBeNull();
  });

  it("is left out of the peek's settled pane, and stays on the page's", async () => {
    await show({ look: "flow", resumeOnRow: true }, true);
    expect(screen.getByText(/^Ended\. You can resume it until /)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Resume" })).toBeNull();
    cleanup();
    await show({}, true);
    expect(screen.getByRole("button", { name: "Resume" })).toBeTruthy();
  });

  it.each([false, true])("stays in the flow look where no row has it, with its terminal closed: %s", async (closed) => {
    await show({ look: "flow" }, closed);
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Resume" }).disabled).toBe(false);
  });

  it.each([false, true])("draws every button under the peek's terminal in the terminal's own colours, which stay dark in the light theme, with its terminal closed: %s", async (closed) => {
    await show({ look: "flow" }, closed);
    const looks = screen.getAllByRole("button").map((b) => b.className);
    expect(looks).toHaveLength(closed ? 1 : 2);
    for (const look of looks) {
      expect(look).toContain("text-(--flow-term-text)");
      expect(look).not.toContain("neutral");
    }
    cleanup();
    await show({}, closed);
    for (const one of screen.getAllByRole("button")) expect(one.className).not.toContain("--flow");
  });
});

describe("factory build session", () => {
  const built = (state: "working" | "failed" | "finished"): AnyRecord => ({
    kind: "session",
    owner: ME,
    version: 3,
    deleted: false,
    body: { id: "s1", workspace: "w1", terminal: "t1", model: "opus", state, name: null, since: Date.now(), conversation: "c1", run: "o__r__12__1" },
  });

  it("shows its ended page with no Resume and no resume date once its terminal record is deleted", async () => {
    vi.useRealTimers();
    const records = [workspace(ME, "w1", "fac/12-1"), terminal(ME, "t1", "w1", "running", { deleted: true, version: 2 }), built("failed")];
    const state = { ...emptyState, synced: true, records };
    await renderApp(withFleet(<TerminalPane id="t1" running={false} name="opus" here />, { state, sent: state, machines: fleet(records, settings(), {}, [ME]) }), "/terminals/t1");
    const shown = screen.getByTestId("terminal-pane");
    expect(within(shown).getByRole("heading", { name: "fac/12-1" })).toBeTruthy();
    expect(within(shown).getByText("Ended. It resumes through its run.")).toBeTruthy();
    expect(screen.queryByText(/resume it until/)).toBeNull();
    expect(screen.queryByRole("button", { name: "Resume" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Forget" })).toBeNull();
  });

  it("offers no Resume beside Clear on its ended terminal that is still there", async () => {
    const records = [workspace(ME, "w1", "fac/12-1"), terminal(ME, "t1", "w1", "exited"), built("finished")];
    const state = { ...emptyState, synced: true, records };
    await renderApp(
      withFleet(
        <TerminalActions onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
          <TerminalPane id="t1" running={false} name="opus" here />
        </TerminalActions>,
        { state, sent: state, machines: fleet(records, settings(), {}, [ME]) },
      ),
      "/terminals/t1",
    );
    const socket = FakeSocket.last();
    act(() => socket.open());
    act(() => socket.end(1000, "exited"));
    expect(screen.getByRole("button", { name: "Clear" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Resume" })).toBeNull();
  });

  it("offers its stuck run's Retry and Resume, with Clear, under its ended terminal that is still there", async () => {
    vi.useRealTimers();
    const run = "o__r__12__1";
    const retry = { id: `run_stuck:${run}`, kind: "run_stuck", project: "p1", machine: ME, machine_name: "studio", what: "Run stuck", todo: "", terminal: null, issue_url: null, pr_url: null, retryable: true };
    fakeDaemon({ "GET /api/attention": () => json(200, { items: [retry] }) });
    const records = [workspace(ME, "w1", "fac/12-1"), terminal(ME, "t1", "w1", "exited"), built("finished")];
    const all = factoryStatus("p1", {});
    const factory = { p1: { ...all.p1, held_up: [heldUp({ run, kind: "stuck", reason: "gate red three times", sessions: ["s1"], retryable: true, approved_at: "2026-12-01T00:00:00Z" })] } };
    const state = { ...emptyState, synced: true, records, factory };
    await renderApp(
      withFleet(
        <TerminalActions onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
          <TerminalPane id="t1" running={false} name="opus" here />
        </TerminalActions>,
        { state, sent: state, machines: fleet(records, settings(), {}, [ME]) },
      ),
      "/terminals/t1",
    );
    const socket = FakeSocket.last();
    act(() => socket.open());
    expect(screen.queryByTestId("resume-run")).toBeNull();
    act(() => socket.end(1000, "exited"));
    expect(screen.getByRole("button", { name: "Clear" })).toBeTruthy();
    expect(screen.getByText("gate red three times")).toBeTruthy();
    expect(await screen.findByRole("button", { name: "Retry" })).toBeTruthy();
    expect(screen.getByTestId("resume-run")).toBeTruthy();
  });

  it("leaves its stuck run's actions to the peek that shows its ended terminal", async () => {
    vi.useRealTimers();
    const run = "o__r__12__1";
    const retry = { id: `run_stuck:${run}`, kind: "run_stuck", project: "p1", machine: ME, machine_name: "studio", what: "Run stuck", todo: "", terminal: null, issue_url: null, pr_url: null, retryable: true };
    fakeDaemon({ "GET /api/attention": () => json(200, { items: [retry] }) });
    const records = [workspace(ME, "w1", "fac/12-1"), terminal(ME, "t1", "w1", "exited"), built("finished")];
    const all = factoryStatus("p1", {});
    const factory = { p1: { ...all.p1, held_up: [heldUp({ run, kind: "stuck", reason: "gate red three times", sessions: ["s1"], retryable: true, approved_at: "2026-12-01T00:00:00Z" })] } };
    const state = { ...emptyState, synced: true, records, factory };
    await renderApp(
      withFleet(
        <TerminalActions onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
          <TerminalPane id="t1" running={false} name="opus" here look="flow" />
        </TerminalActions>,
        { state, sent: state, machines: fleet(records, settings(), {}, [ME]) },
      ),
      "/terminals/t1",
    );
    const socket = FakeSocket.last();
    act(() => socket.open());
    act(() => socket.end(1000, "exited"));
    expect(screen.getByRole("button", { name: "Clear" })).toBeTruthy();
    expect(screen.queryByText("gate red three times")).toBeNull();
    expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
    expect(screen.queryByTestId("resume-run")).toBeNull();
  });

  it("offers its stuck run's Retry alone under its ended terminal when the session has no conversation to resume", async () => {
    vi.useRealTimers();
    const run = "o__r__12__1";
    const retry = { id: `run_stuck:${run}`, kind: "run_stuck", project: "p1", machine: ME, machine_name: "studio", what: "Run stuck", todo: "", terminal: null, issue_url: null, pr_url: null, retryable: true };
    fakeDaemon({ "GET /api/attention": () => json(200, { items: [retry] }) });
    const recorded = built("finished");
    const records = [workspace(ME, "w1", "fac/12-1"), terminal(ME, "t1", "w1", "exited"), { ...recorded, body: { ...recorded.body, conversation: undefined } } as AnyRecord];
    const all = factoryStatus("p1", {});
    const factory = { p1: { ...all.p1, held_up: [heldUp({ run, kind: "stuck", reason: "gate red three times", sessions: ["s1"], retryable: true, approved_at: "2026-12-01T00:00:00Z" })] } };
    const state = { ...emptyState, synced: true, records, factory };
    await renderApp(
      withFleet(
        <TerminalActions onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
          <TerminalPane id="t1" running={false} name="opus" here />
        </TerminalActions>,
        { state, sent: state, machines: fleet(records, settings(), {}, [ME]) },
      ),
      "/terminals/t1",
    );
    const socket = FakeSocket.last();
    act(() => socket.open());
    act(() => socket.end(1000, "exited"));
    expect(screen.getByRole("button", { name: "Clear" })).toBeTruthy();
    expect(screen.getByText("gate red three times")).toBeTruthy();
    expect(await screen.findByRole("button", { name: "Retry" })).toBeTruthy();
    expect(screen.queryByTestId("resume-run")).toBeNull();
  });
});

describe("the background of an ended or stuck session's page", () => {
  const RUN = "o__r__12__1";
  const REASON = "gate red three times";
  const closed = terminal(ME, "t1", "w1", "running", { deleted: true, version: 2 });
  const exited = terminal(ME, "t1", "w1", "exited");
  const live = terminal(ME, "t1", "w1", "running");
  const session = (run?: string): AnyRecord => ({
    kind: "session",
    owner: ME,
    version: 3,
    deleted: false,
    body: { id: "s1", workspace: "w1", terminal: "t1", model: "opus", state: "failed", name: null, since: Date.now(), conversation: "c1", run },
  });
  const show = async (shown: AnyRecord[], { look, stuck = false, running = false }: { look?: "flow"; stuck?: boolean; running?: boolean } = {}) => {
    const records = [workspace(ME, "w1", "auth-fix"), ...shown];
    const all = factoryStatus("p1", {});
    const factory: Record<string, FactoryStatus> = stuck ? { p1: { ...all.p1, held_up: [heldUp({ run: RUN, kind: "stuck", reason: REASON, sessions: ["s1"], approved_at: "2026-12-01T00:00:00Z" })] } } : {};
    const state = { ...emptyState, synced: true, records, factory };
    await renderApp(
      withFleet(<TerminalPane id="t1" running={running} name="opus" here look={look} />, { state, sent: state, machines: fleet(records, settings(), {}, [ME]) }),
      "/terminals/t1",
    );
    return screen.getByTestId("terminal-pane");
  };
  const end = () => {
    const socket = FakeSocket.last();
    act(() => socket.open());
    act(() => socket.end(1000, "exited"));
  };
  const refuse = (pane: HTMLElement) => {
    const big = new File(["x"], "video.mov");
    Object.defineProperty(big, "size", { value: MAX_FILE_BYTES + 1 });
    fireEvent.drop(pane, { dataTransfer: { types: ["Files"], files: [big], items: [{ kind: "file" }] } });
  };
  const backgrounds = (element: Element) => [...element.classList].filter((name) => name.startsWith("bg-"));
  const ambers = (element: Element) => [...element.classList].filter((name) => name.startsWith("text-amber-"));
  const strip = (pane: HTMLElement, text: string) => {
    const found = [...pane.children].find((child) => child.textContent?.includes(text));
    if (!found) throw new Error(`no strip says ${text}`);
    return found;
  };

  beforeEach(() => {
    fakeDaemon({ "GET /api/attention": () => json(200, { items: [] }) });
  });

  it.each([
    ["an ended session", session(), false, "Resume"],
    ["an ended build session", session(RUN), false, "Ended. It resumes through its run."],
    ["a stuck build session", session(RUN), true, REASON],
  ])("follows the theme for %s whose terminal is gone", async (_, record, stuck, text) => {
    const pane = await show([closed, record], { stuck });
    expect(within(pane).getByText(text)).toBeTruthy();
    expect(backgrounds(pane)).toEqual(["bg-neutral-950"]);
  });

  it.each([
    ["an ended session", session()],
    ["an ended build session", session(RUN)],
  ])("is the Flow terminal colour for %s in the Flow look", async (_, record) => {
    expect(backgrounds(await show([closed, record], { look: "flow" }))).toEqual(["bg-(--flow-term)"]);
  });

  it("follows the theme under an ended terminal that is still there, for its status line and its stuck run, and leaves the terminal black", async () => {
    const pane = await show([exited, session(RUN)], { stuck: true });
    end();
    expect(backgrounds(strip(pane, "Failed"))).toEqual(["bg-neutral-950"]);
    expect(backgrounds(strip(pane, REASON))).toEqual(["bg-neutral-950"]);
    expect(backgrounds(pane)).toEqual(["bg-black"]);
    expect(backgrounds(pane.children[0])).toEqual([]);
  });

  it.each([
    ["follows the theme", undefined, ["bg-neutral-950"], ["text-amber-300"]],
    ["stays the Flow terminal colour in the Flow look", "flow", [], ["text-amber-400"]],
  ] as const)("%s for the line that says a file was not sent, in an amber that reads on it", async (_, look, background, amber) => {
    const pane = await show([live, session()], { look, running: true });
    refuse(pane);
    expect(backgrounds(strip(pane, "video.mov"))).toEqual(background);
    expect(ambers(strip(pane, "video.mov"))).toEqual(amber);
  });

  it.each([
    ["follows the theme", undefined, ["bg-neutral-950"], ["text-amber-300"]],
    ["stays the Flow terminal colour in the Flow look", "flow", [], ["text-amber-400"]],
  ] as const)("%s for the line that says the terminal lost its connection, in an amber that reads on it", async (_, look, background, amber) => {
    const pane = await show([live, session()], { look, running: true });
    const socket = FakeSocket.last();
    act(() => socket.open());
    act(() => socket.end(1006));
    expect(backgrounds(strip(pane, "Disconnected; reconnecting"))).toEqual(background);
    expect(ambers(strip(pane, "Disconnected; reconnecting"))).toEqual(amber);
  });

  it("stays the Flow terminal colour under a terminal in the Flow look", async () => {
    const pane = await show([exited, session()], { look: "flow" });
    end();
    expect(backgrounds(strip(pane, "Failed"))).toEqual([]);
    expect(backgrounds(pane)).toEqual(["bg-(--flow-term)"]);
  });
});
