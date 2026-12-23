import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Mark, SessionState } from "../api";
import { fakeDaemon, json, renderApp, type Routes } from "../test-utils";
import { STEPS_EVERY } from "../trailRead";
import { StepsPart } from "./StepsPart";

const MIN = 60_000;
const start = Date.now() - 30 * MIN;
const tool = (name: string, text: string, at: number): Mark => ({ kind: "tool", tool: name, text, at: start + at * MIN });
const trail: Mark[] = [{ kind: "prompt", text: "Build issue #42", at: start }, tool("Read", "Read a.ts", 1), tool("Bash", "$ npm test", 4), tool("Edit", "Edit a.ts", 17), tool("Bash", "$ npm test", 28)];

const clock = (ms: number) => {
  const at = new Date(ms);
  return `${String(at.getHours()).padStart(2, "0")}:${String(at.getMinutes()).padStart(2, "0")}`;
};

const answers = (steps: Mark[]): Routes => ({ "POST /api/sessions/:id/trail": () => json(200, { steps }) });

async function part(state: SessionState = "working", routes: Routes = answers(trail)) {
  const daemon = fakeDaemon(routes);
  const shown = await renderApp(<StepsPart session="s1" state={state} />);
  return { ...shown, daemon };
}

const region = () => screen.findByRole("region", { name: "What it has done" });
const slider = () => screen.findByRole("slider", { name: "Steps, by time" });
const readout = () => document.querySelector("[data-readout]")!.textContent;

afterEach(() => vi.unstubAllGlobals());

describe("the peek's steps", () => {
  it("opens on the step a working session is on, how long ago it started and which run of it this is", async () => {
    await part();
    await slider();
    expect(readout()).toContain("npm test");
    expect(readout()).toContain("Now");
    expect(readout()).toContain("started 2m ago");
    expect(readout()).toContain("run 2 of 2");
    expect((await region()).textContent).toContain(clock(start));
    for (const lane of ["Read 1", "Edit 1", "Run 2"]) expect(within(await region()).getByText((_, el) => el?.getAttribute("data-lane-name") !== null && el?.textContent === lane)).toBeDefined();
  });

  it("calls the last step of a session that stopped its last, at its time, and never now", async () => {
    await part("idle", answers([...trail, { kind: "done", text: "", at: start + 29 * MIN }]));
    await slider();
    expect(readout()).toContain("Last step");
    expect(readout()).toContain(clock(start + 28 * MIN));
    expect(readout()).toContain("turn ended 1m 0s later");
    expect(readout()).not.toContain("Now");
  });

  it("walks the steps with the arrow keys, and End goes back to the latest", async () => {
    await part();
    const strip = await slider();
    expect(strip.getAttribute("aria-valuenow")).toBe("5");
    act(() => strip.focus());
    fireEvent.keyDown(strip, { key: "ArrowLeft" });
    expect(readout()).toContain("a.ts");
    expect(readout()).toContain("next step 11m 0s later");
    expect(strip.getAttribute("aria-valuetext")).toContain("Edit a.ts");
    fireEvent.keyDown(strip, { key: "Home" });
    expect(readout()).toContain("Build issue #42");
    fireEvent.keyDown(strip, { key: "ArrowLeft" });
    expect(strip.getAttribute("aria-valuenow")).toBe("1");
    fireEvent.keyDown(strip, { key: "End" });
    expect(strip.getAttribute("aria-valuenow")).toBe("5");
    fireEvent.keyDown(strip, { key: "Home" });
    fireEvent.blur(strip);
    expect(strip.getAttribute("aria-valuenow")).toBe("5");
  });

  it("follows the pointer along the strip and goes back to the latest when it leaves", async () => {
    await part();
    const strip = await slider();
    strip.getBoundingClientRect = () => ({ left: 100, width: 300, top: 0, height: 40, right: 400, bottom: 40, x: 100, y: 0, toJSON: () => ({}) });
    fireEvent.pointerMove(strip, { clientX: 140, pointerType: "mouse" });
    expect(readout()).toContain("npm test");
    expect(readout()).toContain("run 1 of 2");
    fireEvent.pointerLeave(strip, { pointerType: "mouse" });
    expect(readout()).toContain("run 2 of 2");
  });

  it("keeps the step a finger was dragged to once it lifts", async () => {
    await part();
    const strip = await slider();
    strip.getBoundingClientRect = () => ({ left: 100, width: 300, top: 0, height: 40, right: 400, bottom: 40, x: 100, y: 0, toJSON: () => ({}) });
    fireEvent.pointerMove(strip, { clientX: 140, pointerType: "touch", buttons: 0 });
    expect(readout()).toContain("run 2 of 2");
    fireEvent.pointerDown(strip, { clientX: 390, pointerType: "touch", buttons: 1 });
    fireEvent.pointerMove(strip, { clientX: 140, pointerType: "touch", buttons: 1 });
    fireEvent.pointerLeave(strip, { pointerType: "touch" });
    expect(readout()).toContain("run 1 of 2");
  });

  it("marks every run of the command shown", async () => {
    await part();
    await slider();
    expect(document.querySelectorAll("[data-step][data-same]")).toHaveLength(2);
  });

  it("names the longest step, and a press goes to it", async () => {
    await part();
    fireEvent.click(await screen.findByRole("button", { name: "Longest step 13m 0s: npm test" }));
    expect(readout()).toContain("run 1 of 2");
    expect(document.activeElement).toBe(await slider());
  });

  it("shows nothing for a session with no steps, or whose machine no longer has them", async () => {
    const { daemon, unmount } = await part("working", answers([]));
    await waitFor(() => expect(screen.queryByRole("region", { name: "What it has done" })).toBeNull());
    expect(daemon.reads.filter((r) => r.url.endsWith("/trail"))).toHaveLength(1);
    unmount();
    await part("failed", { "POST /api/sessions/:id/trail": () => json(404, { error: "no such session" }) });
    await waitFor(() => expect(screen.queryByRole("region", { name: "What it has done" })).toBeNull());
  });

  it("says so when the first read failed, and shows the steps once a later one works", async () => {
    const { daemon, client } = await part("idle", { "POST /api/sessions/:id/trail": () => json(503, { error: "rack-1 is offline" }) });
    expect(await within(await region()).findByText("Could not read its steps")).toBeDefined();
    expect(screen.queryByRole("slider")).toBeNull();
    daemon.answer("POST /api/sessions/:id/trail", () => json(200, { steps: trail }));
    await act(() => client.invalidateQueries({ queryKey: ["trail", "s1"] }));
    await slider();
    expect(screen.queryByText("Could not read its steps")).toBeNull();
  });

  it("holds its place while the first read is on its way", async () => {
    await part("working", { "POST /api/sessions/:id/trail": () => new Promise<Response>(() => {}) });
    expect((await region()).getAttribute("aria-busy")).toBe("true");
    expect(screen.queryByRole("slider")).toBeNull();
  });

  it("reads again on a timer only while the session works, and once more when it stops", async () => {
    let turn: (state: SessionState) => void = () => {};
    function Host() {
      const [state, setState] = useState<SessionState>("working");
      useEffect(() => {
        turn = setState;
      }, []);
      return <StepsPart session="s1" state={state} />;
    }
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval"], shouldAdvanceTime: true });
    try {
      const daemon = fakeDaemon(answers(trail));
      const reads = () => daemon.reads.filter((r) => r.url.endsWith("/trail")).length;
      const pass = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
      await renderApp(<Host />);
      await slider();
      expect(reads()).toBe(1);
      daemon.answer("POST /api/sessions/:id/trail", () => json(200, { steps: [...trail, tool("Read", "Read b.ts", 29)] }));
      await pass(STEPS_EVERY);
      expect(reads()).toBe(2);
      expect(readout()).toContain("b.ts");
      const working = reads();
      act(() => turn("idle"));
      await pass(STEPS_EVERY / 2);
      expect(reads()).toBe(working + 1);
      await pass(STEPS_EVERY * 5);
      expect(reads()).toBe(working + 1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("keeps the steps it has when a later read fails, and says they are not the newest", async () => {
    const { daemon, client } = await part("idle");
    await slider();
    daemon.answer("POST /api/sessions/:id/trail", () => json(503, { error: "rack-1 is offline" }));
    await act(() => client.invalidateQueries({ queryKey: ["trail", "s1"] }));
    expect(await screen.findByText("Could not read newer steps")).toBeDefined();
    expect(readout()).toContain("npm test");
  });
});
