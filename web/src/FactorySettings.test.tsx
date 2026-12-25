import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ProjectFactory } from "./api";
import { ProjectFactoryControls } from "./FactorySettings";
import { json, mockFetch, renderApp } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

describe("ProjectFactoryControls", () => {
  const project = { id: "p1", name: "demo", repo: "https://github.com/acme/demo.git" };

  it("sends the whole setting when the switch is flipped", async () => {
    const calls = mockFetch(json(200, { factory: { on: true, logins: [], login: "", paused: false } }));
    await renderApp(<ProjectFactoryControls project={project} factory={{ on: false, logins: [], login: "", paused: false, priority: "normal" }} />);
    const toggle = screen.getByRole("switch", { name: "Factory for demo" });
    expect((toggle as HTMLInputElement).checked).toBe(false);
    fireEvent.click(toggle);
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toEqual({ url: "/api/projects/p1/factory", method: "POST", body: { on: true, paused: false } });
  });

  it("keeps the held login and sends a typed one with Save logins", async () => {
    const calls = mockFetch(json(200, { factory: { on: true, logins: ["other"], login: "other", paused: false } }));
    await renderApp(<ProjectFactoryControls project={project} factory={{ on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" }} />);
    expect((screen.getByLabelText("GitHub logins for demo") as HTMLInputElement).value).toBe("bot");
    expect(screen.queryByRole("button", { name: "Save logins" })).toBeNull();
    fireEvent.change(screen.getByLabelText("GitHub logins for demo"), { target: { value: " other " } });
    fireEvent.click(screen.getByRole("button", { name: "Save logins" }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0].body).toEqual({ on: true, paused: false, logins: ["other"] });
  });

  it("shows and saves two logins as one field, in order", async () => {
    const calls = mockFetch(json(200, { factory: { on: true, logins: ["tomkaczocha", "rawphp"], login: "tomkaczocha", paused: false } }));
    await renderApp(<ProjectFactoryControls project={project} factory={{ on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" }} />);
    const box = () => screen.getByLabelText("GitHub logins for demo") as HTMLInputElement;
    fireEvent.change(box(), { target: { value: "tomkaczocha, rawphp" } });
    fireEvent.click(screen.getByRole("button", { name: "Save logins" }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0].body).toEqual({ on: true, paused: false, logins: ["tomkaczocha", "rawphp"] });
    await waitFor(() => expect(screen.queryByRole("button", { name: "Save logins" })).toBeNull());
    expect(box().value).toBe("tomkaczocha, rawphp");
  });

  it("shows a held list of two logins joined, with no save until the list differs", async () => {
    mockFetch();
    await renderApp(<ProjectFactoryControls project={project} factory={{ on: true, logins: ["tomkaczocha", "rawphp"], login: "tomkaczocha", paused: false, priority: "normal" }} />);
    const box = screen.getByLabelText("GitHub logins for demo") as HTMLInputElement;
    expect(box.value).toBe("tomkaczocha, rawphp");
    fireEvent.change(box, { target: { value: "tomkaczocha rawphp" } });
    expect(screen.queryByRole("button", { name: "Save logins" })).toBeNull();
    fireEvent.change(box, { target: { value: "rawphp, tomkaczocha" } });
    expect(screen.getByRole("button", { name: "Save logins" })).toBeDefined();
  });

  const idle = () => new Promise((resolve) => setTimeout(resolve, 0));

  it("builds a second change from the daemon's answer while the props are stale", async () => {
    const calls = mockFetch(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: false } }), json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: true } }));
    await renderApp(<ProjectFactoryControls project={project} factory={{ on: false, logins: [], login: "", paused: false, priority: "normal" }} />);
    fireEvent.click(screen.getByRole("switch", { name: "Factory for demo" }));
    await waitFor(() => expect((screen.getByRole("switch", { name: "Factory for demo" }) as HTMLInputElement).checked).toBe(true));
    await waitFor(() => expect((screen.getByRole("switch", { name: "Factory for demo" }) as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(screen.getByRole("switch", { name: "Factory for demo" }));
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[1].body).toEqual({ on: true, paused: true, logins: ["bot"] });
  });

  it("keeps a saved login after Save login while the props are stale", async () => {
    const calls = mockFetch(json(200, { factory: { on: true, logins: ["bot2"], login: "bot2", paused: false } }), json(200, { factory: { on: true, logins: ["bot2"], login: "bot2", paused: true } }));
    await renderApp(<ProjectFactoryControls project={project} factory={{ on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" }} />);
    fireEvent.change(screen.getByLabelText("GitHub logins for demo"), { target: { value: "bot2" } });
    fireEvent.click(screen.getByRole("button", { name: "Save logins" }));
    await waitFor(() => expect(screen.queryByRole("button", { name: "Save logins" })).toBeNull());
    expect((screen.getByLabelText("GitHub logins for demo") as HTMLInputElement).value).toBe("bot2");
    await waitFor(() => expect((screen.getByRole("switch", { name: "Factory for demo" }) as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(screen.getByRole("switch", { name: "Factory for demo" }));
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[1].body).toEqual({ on: true, paused: true, logins: ["bot2"] });
  });

  it("sends the saved login, never one typed and not saved, from the switch", async () => {
    const calls = mockFetch(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: true } }));
    await renderApp(<ProjectFactoryControls project={project} factory={{ on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" }} />);
    fireEvent.change(screen.getByLabelText("GitHub logins for demo"), { target: { value: "other" } });
    fireEvent.click(screen.getByRole("switch", { name: "Factory for demo" }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0].body).toEqual({ on: true, paused: true, logins: ["bot"] });
    await act(idle);
  });

  it("keeps a login typed and never saved when another change succeeds", async () => {
    mockFetch(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: true } }));
    await renderApp(<ProjectFactoryControls project={project} factory={{ on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" }} />);
    fireEvent.change(screen.getByLabelText("GitHub logins for demo"), { target: { value: "other" } });
    fireEvent.click(screen.getByRole("switch", { name: "Factory for demo" }));
    await waitFor(() => expect((screen.getByRole("switch", { name: "Factory for demo" }) as HTMLInputElement).checked).toBe(false));
    await waitFor(() => expect((screen.getByRole("switch", { name: "Factory for demo" }) as HTMLButtonElement).disabled).toBe(false));
    expect((screen.getByLabelText("GitHub logins for demo") as HTMLInputElement).value).toBe("other");
    expect(screen.getByRole("button", { name: "Save logins" })).toBeDefined();
  });

  it("keeps the value last sent through settings that have not caught up, and drops it once they move", async () => {
    let set: (f: ProjectFactory) => void = () => {};
    function Harness() {
      const [f, setF] = useState<ProjectFactory>({ on: false, logins: [], login: "", paused: false, priority: "normal" });
      set = setF;
      return <ProjectFactoryControls project={project} factory={f} />;
    }
    const calls = mockFetch(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: false } }), json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: false } }));
    await renderApp(<Harness />);
    const toggle = () => screen.getByRole("switch", { name: "Factory for demo" });
    fireEvent.click(toggle());
    await waitFor(() => expect((toggle() as HTMLInputElement).checked).toBe(true));
    act(() => set({ on: false, logins: [], login: "", paused: false, priority: "normal" }));
    expect((toggle() as HTMLInputElement).checked).toBe(true);
    act(() => set({ on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" }));
    act(() => set({ on: false, logins: ["bot"], login: "bot", paused: false, priority: "normal" }));
    expect((toggle() as HTMLInputElement).checked).toBe(false);
    await waitFor(() => expect((toggle() as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(toggle());
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[1].body).toEqual({ on: true, paused: false, logins: ["bot"] });
  });

  it("keeps login typed while Save login is on its way, and clears what the save sent", async () => {
    let answer: (r: Response) => void = () => {};
    const later = new Promise<Response>((resolve) => (answer = resolve));
    mockFetch(later as unknown as Response);
    await renderApp(<ProjectFactoryControls project={project} factory={{ on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" }} />);
    const box = () => screen.getByLabelText("GitHub logins for demo") as HTMLInputElement;
    fireEvent.change(box(), { target: { value: "bot2" } });
    fireEvent.click(screen.getByRole("button", { name: "Save logins" }));
    fireEvent.change(box(), { target: { value: "bot3" } });
    await act(async () => answer(json(200, { factory: { on: true, logins: ["bot2"], login: "bot2", paused: false } })));
    await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
    expect(box().value).toBe("bot3");
    expect(screen.getByRole("button", { name: "Save logins" })).toBeDefined();
  });

  it("clears what Save login sent, so the login the settings then hold shows", async () => {
    let set: (f: ProjectFactory) => void = () => {};
    function Harness() {
      const [f, setF] = useState<ProjectFactory>({ on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" });
      set = setF;
      return <ProjectFactoryControls project={project} factory={f} />;
    }
    mockFetch(json(200, { factory: { on: true, logins: ["bot2"], login: "bot2", paused: false } }));
    await renderApp(<Harness />);
    const box = () => screen.getByLabelText("GitHub logins for demo") as HTMLInputElement;
    fireEvent.change(box(), { target: { value: "bot2" } });
    fireEvent.click(screen.getByRole("button", { name: "Save logins" }));
    await waitFor(() => expect(screen.queryByRole("button", { name: "Save logins" })).toBeNull());
    act(() => set({ on: true, logins: ["bot3"], login: "bot3", paused: false, priority: "normal" }));
    expect(box().value).toBe("bot3");
    expect(screen.queryByRole("button", { name: "Save logins" })).toBeNull();
  });

  it("keeps a chain of changes through settings that catch up one at a time", async () => {
    let set: (f: ProjectFactory) => void = () => {};
    function Harness() {
      const [f, setF] = useState<ProjectFactory>({ on: false, logins: [], login: "", paused: false, priority: "normal" });
      set = setF;
      return <ProjectFactoryControls project={project} factory={f} />;
    }
    const a1 = { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" as const };
    const a2 = { on: true, logins: ["bot"], login: "bot", paused: true, priority: "normal" as const };
    mockFetch(json(200, { factory: a1 }), json(200, { factory: a2 }));
    await renderApp(<Harness />);
    const toggle = () => screen.getByRole("switch", { name: "Factory for demo" });
    fireEvent.click(toggle());
    await waitFor(() => expect((toggle() as HTMLInputElement).checked).toBe(true));
    await waitFor(() => expect((toggle() as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(toggle());
    await waitFor(() => expect((toggle() as HTMLInputElement).checked).toBe(false));
    act(() => set(a1));
    expect((toggle() as HTMLInputElement).checked).toBe(false);
    act(() => set(a2));
    expect((toggle() as HTMLInputElement).checked).toBe(false);
    act(() => set({ on: true, logins: ["x"], login: "x", paused: false, priority: "normal" }));
    expect((toggle() as HTMLInputElement).checked).toBe(true);
  });

  type Setting = ProjectFactory;
  function controls(first: Setting) {
    const hold: { set: (f: Setting) => void } = { set: () => {} };
    function Harness() {
      const [f, setF] = useState(first);
      hold.set = setF;
      return <ProjectFactoryControls project={project} factory={f} />;
    }
    return {
      Harness,
      set: (f: Setting) => act(() => hold.set(f)),
      toggle: () => screen.getByRole("switch", { name: "Factory for demo" }),
      reads: () => String((screen.getByRole("switch", { name: "Factory for demo" }) as HTMLInputElement).checked),
      box: () => screen.getByLabelText("GitHub logins for demo") as HTMLInputElement,
      ready: () => waitFor(() => expect((screen.getByRole("switch", { name: "Factory for demo" }) as HTMLButtonElement).disabled).toBe(false)),
    };
  }

  it("keeps a chain whose answers come in sorted key order, as the daemon's do", async () => {
    const c = controls({ on: false, logins: [], login: "", paused: false, priority: "normal" });
    mockFetch(json(200, { factory: { logins: ["bot"], login: "bot", on: true, paused: false } }), json(200, { factory: { logins: ["bot"], login: "bot", on: true, paused: true } }));
    await renderApp(<c.Harness />);
    fireEvent.click(c.toggle());
    await waitFor(() => expect((c.toggle() as HTMLInputElement).checked).toBe(true));
    await c.ready();
    fireEvent.click(c.toggle());
    await waitFor(() => expect(c.reads()).toBe("false"));
    c.set({ on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" });
    expect(c.reads()).toBe("false");
    c.set({ on: true, logins: ["bot"], login: "bot", paused: true, priority: "normal" });
    expect(c.reads()).toBe("false");
    c.set({ on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" });
    expect(c.reads()).toBe("true");
  });

  it("keeps the answer of a change still pending when the settings catch up to the one before", async () => {
    let answer: (r: Response) => void = () => {};
    const later = new Promise<Response>((resolve) => (answer = resolve));
    const c = controls({ on: false, logins: [], login: "", paused: false, priority: "normal" });
    const calls = mockFetch(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: false } }), later as unknown as Response, json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: false } }));
    await renderApp(<c.Harness />);
    fireEvent.click(c.toggle());
    await waitFor(() => expect((c.toggle() as HTMLInputElement).checked).toBe(true));
    await c.ready();
    fireEvent.click(c.toggle());
    c.set({ on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" });
    await act(async () => answer(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: true } })));
    await c.ready();
    expect(c.reads()).toBe("false");
    fireEvent.click(c.toggle());
    await waitFor(() => expect(calls).toHaveLength(3));
    expect(calls[2].body).toEqual({ on: true, paused: false, logins: ["bot"] });
  });

  it("follows a change made elsewhere that arrives after its own change took effect and before the answer", async () => {
    let answer: (r: Response) => void = () => {};
    const later = new Promise<Response>((resolve) => (answer = resolve));
    const c = controls({ on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" });
    const calls = mockFetch(later as unknown as Response, json(200, { factory: { on: true, logins: ["ops"], login: "ops", paused: false } }));
    await renderApp(<c.Harness />);
    fireEvent.click(c.toggle());
    c.set({ on: true, logins: ["bot"], login: "bot", paused: true, priority: "normal" });
    c.set({ on: true, logins: ["ops"], login: "ops", paused: true, priority: "normal" });
    await act(async () => answer(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: true } })));
    await c.ready();
    expect(c.box().value).toBe("ops");
    fireEvent.click(c.toggle());
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[1].body).toEqual({ on: true, paused: false, logins: ["ops"] });
  });

  it("follows settings that go back to an earlier setting after two changes", async () => {
    const c = controls({ on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" });
    mockFetch(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: true } }), json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: false } }));
    await renderApp(<c.Harness />);
    fireEvent.click(c.toggle());
    await waitFor(() => expect(c.reads()).toBe("false"));
    await c.ready();
    fireEvent.click(c.toggle());
    await waitFor(() => expect(c.reads()).toBe("true"));
    c.set({ on: true, logins: ["bot"], login: "bot", paused: true, priority: "normal" });
    c.set({ on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" });
    c.set({ on: true, logins: ["bot"], login: "bot", paused: true, priority: "normal" });
    expect(c.reads()).toBe("false");
  });

  it("shows the login the coordinator picked after a blank login is saved", async () => {
    const c = controls({ on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" });
    mockFetch(json(200, { factory: { on: true, logins: ["fac-default"], login: "fac-default", paused: false } }));
    await renderApp(<c.Harness />);
    fireEvent.change(c.box(), { target: { value: "" } });
    fireEvent.click(screen.getByRole("button", { name: "Save logins" }));
    await waitFor(() => expect(screen.queryByRole("button", { name: "Save logins" })).toBeNull());
    expect(c.box().value).toBe("fac-default");
  });

  it("never shows or sends the placeholder of an answer that says it is unreadable", async () => {
    const c = controls({ on: false, logins: ["bot"], login: "bot", paused: false, priority: "normal" });
    const calls = mockFetch(json(200, { unreadable: true, factory: { on: true, logins: ["•••"], login: "•••", paused: false } }), json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: true } }));
    await renderApp(<c.Harness />);
    fireEvent.click(c.toggle());
    await waitFor(() => expect(calls).toHaveLength(1));
    await c.ready();
    expect(c.box().value).toBe("bot");
    expect((c.toggle() as HTMLInputElement).checked).toBe(true);
    fireEvent.click(c.toggle());
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[1].body).toEqual({ on: true, paused: true, logins: ["bot"] });
  });

  it("keeps the priority it holds, never the placeholder, through a chain of unreadable answers", async () => {
    const start: ProjectFactory = { on: false, logins: ["bot"], login: "bot", paused: false, priority: "low" };
    const a1: ProjectFactory = { ...start, on: true };
    const a2: ProjectFactory = { ...a1, paused: true };
    const c = controls(start);
    const unreadable = (f: ProjectFactory) => json(200, { unreadable: true, factory: { on: f.on, logins: ["•••"], login: "•••", paused: f.paused, priority: "•••" } });
    const calls = mockFetch(unreadable(a1), unreadable(a2));
    await renderApp(<c.Harness />);
    fireEvent.click(c.toggle());
    await waitFor(() => expect((c.toggle() as HTMLInputElement).checked).toBe(true));
    await c.ready();
    fireEvent.click(c.toggle());
    await waitFor(() => expect(c.reads()).toBe("false"));
    c.set(a1);
    expect(c.reads()).toBe("false");
    c.set(a2);
    expect(c.reads()).toBe("false");
    expect(calls).toHaveLength(2);
    expect(document.body.textContent).not.toContain("•••");
  });

  it("sends the login the daemon chose at turn-on in the very next change, before any settings arrive", async () => {
    const c = controls({ on: false, logins: [], login: "", paused: false, priority: "normal" });
    const calls = mockFetch(json(200, { unreadable: true, factory: { on: true, logins: ["•••"], login: "•••", paused: false }, default_login: "bot" }), json(200, { unreadable: false, factory: { on: true, logins: ["bot"], login: "bot", paused: true } }));
    await renderApp(<c.Harness />);
    fireEvent.click(c.toggle());
    await waitFor(() => expect(calls).toHaveLength(1));
    await c.ready();
    expect(calls[0].body).toEqual({ on: true, paused: false });
    expect(c.box().value).toBe("bot");
    fireEvent.click(c.toggle());
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[1].body).toEqual({ on: true, paused: true, logins: ["bot"] });
  });

  it("keeps the login Save login sent, not the one held before, when the daemon answers it is unreadable", async () => {
    const c = controls({ on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" });
    const calls = mockFetch(json(200, { unreadable: true, factory: { on: true, logins: ["•••"], login: "•••", paused: false } }), json(200, { factory: { on: true, logins: ["bot2"], login: "bot2", paused: true } }));
    await renderApp(<c.Harness />);
    fireEvent.change(c.box(), { target: { value: "bot2" } });
    fireEvent.click(screen.getByRole("button", { name: "Save logins" }));
    await waitFor(() => expect(calls).toHaveLength(1));
    await c.ready();
    expect(c.box().value).toBe("bot2");
    expect(screen.queryByRole("button", { name: "Save logins" })).toBeNull();
    fireEvent.click(c.toggle());
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[1].body).toEqual({ on: true, paused: true, logins: ["bot2"] });
  });

  it("clears typing that differs from the login sent only by spaces when the daemon answers it is unreadable", async () => {
    const c = controls({ on: true, logins: ["bot2"], login: "bot2", paused: false, priority: "normal" });
    const calls = mockFetch(json(200, { unreadable: true, factory: { on: true, logins: ["•••"], login: "•••", paused: true } }), json(200, { factory: { on: true, logins: ["bot2"], login: "bot2", paused: false } }));
    await renderApp(<c.Harness />);
    fireEvent.change(c.box(), { target: { value: " bot2 " } });
    expect(screen.queryByRole("button", { name: "Save logins" })).toBeNull();
    fireEvent.click(c.toggle());
    await waitFor(() => expect(calls).toHaveLength(1));
    await c.ready();
    expect(calls[0].body).toEqual({ on: true, paused: true, logins: ["bot2"] });
    expect(c.box().value).toBe("bot2");
    expect(screen.queryByRole("button", { name: "Save logins" })).toBeNull();
    fireEvent.click(c.toggle());
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[1].body).toEqual({ on: true, paused: false, logins: ["bot2"] });
  });

  it("shows a refusal beside the row", async () => {
    mockFetch(json(422, { error: "only https://github.com repos are in scope" }));
    await renderApp(<ProjectFactoryControls project={project} factory={{ on: false, logins: [], login: "", paused: false, priority: "normal" }} />);
    fireEvent.click(screen.getByRole("switch", { name: "Factory for demo" }));
    expect((await screen.findByRole("alert")).textContent).toContain("only https://github.com repos are in scope");
  });
});

describe("ProjectFactoryControls and the arbiter login", () => {
  const project = { id: "p1", name: "demo", repo: "https://github.com/acme/demo.git" };

  it("leaves the arbiter login the project holds out of every request, through a chain of unreadable answers", async () => {
    const start: ProjectFactory = { on: false, logins: ["bot"], login: "bot", paused: false, priority: "normal", arbiter: "foundry-arbiter" };
    const a1: ProjectFactory = { ...start, on: true };
    const a2: ProjectFactory = { ...a1, paused: true };
    const hold: { set: (f: ProjectFactory) => void } = { set: () => {} };
    function Harness() {
      const [f, setF] = useState(start);
      hold.set = setF;
      return <ProjectFactoryControls project={project} factory={f} />;
    }
    const toggle = () => screen.getByRole("switch", { name: "Factory for demo" });
    const unreadable = (f: ProjectFactory) => json(200, { unreadable: true, factory: { on: f.on, logins: ["•••"], login: "•••", paused: f.paused, priority: "•••" } });
    const calls = mockFetch(unreadable(a1), unreadable(a2));
    await renderApp(<Harness />);
    fireEvent.click(toggle());
    await waitFor(() => expect((toggle() as HTMLInputElement).checked).toBe(true));
    await waitFor(() => expect((toggle() as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(toggle());
    await waitFor(() => expect((toggle() as HTMLInputElement).checked).toBe(false));
    act(() => hold.set(a1));
    expect((toggle() as HTMLInputElement).checked).toBe(false);
    act(() => hold.set(a2));
    expect((toggle() as HTMLInputElement).checked).toBe(false);
    expect(calls).toHaveLength(2);
    expect(calls[0].body).toEqual({ on: true, paused: false, logins: ["bot"] });
    expect(calls[1].body).toEqual({ on: true, paused: true, logins: ["bot"] });
    expect(document.body.textContent).not.toContain("•••");
  });
});

describe("ProjectFactoryControls and the director login", () => {
  const project = { id: "p1", name: "demo", repo: "https://github.com/acme/demo.git" };

  it("has no control for the director login", async () => {
    mockFetch();
    await renderApp(<ProjectFactoryControls project={project} factory={{ on: false, logins: ["bot"], login: "bot", paused: false, priority: "normal", director: "foundry-director" }} />);
    expect(screen.queryByRole("textbox", { name: /director/i })).toBeNull();
    expect(document.body.textContent).not.toContain("foundry-director");
  });

  it("keeps the director login the project holds, and leaves it out of the request, through a chain of unreadable answers", async () => {
    const start: ProjectFactory = { on: false, logins: ["bot"], login: "bot", paused: false, priority: "normal", director: "foundry-director" };
    const a1: ProjectFactory = { ...start, on: true };
    const a2: ProjectFactory = { ...a1, paused: true };
    const hold: { set: (f: ProjectFactory) => void } = { set: () => {} };
    function Harness() {
      const [f, setF] = useState(start);
      hold.set = setF;
      return <ProjectFactoryControls project={project} factory={f} />;
    }
    const toggle = () => screen.getByRole("switch", { name: "Factory for demo" });
    const unreadable = (f: ProjectFactory) => json(200, { unreadable: true, factory: { on: f.on, logins: ["•••"], login: "•••", paused: f.paused, priority: "•••", director: "•••" } });
    const calls = mockFetch(unreadable(a1), unreadable(a2));
    await renderApp(<Harness />);
    fireEvent.click(toggle());
    await waitFor(() => expect((toggle() as HTMLInputElement).checked).toBe(true));
    await waitFor(() => expect((toggle() as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(toggle());
    await waitFor(() => expect((toggle() as HTMLInputElement).checked).toBe(false));
    act(() => hold.set(a1));
    expect((toggle() as HTMLInputElement).checked).toBe(false);
    act(() => hold.set(a2));
    expect((toggle() as HTMLInputElement).checked).toBe(false);
    expect(calls).toHaveLength(2);
    expect(calls[0].body).toEqual({ on: true, paused: false, logins: ["bot"] });
    expect(calls[1].body).toEqual({ on: true, paused: true, logins: ["bot"] });
    expect(document.body.textContent).not.toContain("•••");
  });
});

describe("ProjectFactoryControls and the merge queue", () => {
  it("keeps the queue the project holds, and leaves it out of the request, through a chain of unreadable answers", async () => {
    const project = { id: "p1", name: "demo", repo: "https://github.com/acme/demo.git" };
    const start: ProjectFactory = { on: false, logins: ["bot"], login: "bot", paused: false, priority: "normal", merge_queue: "auto" };
    const a1: ProjectFactory = { ...start, on: true };
    const a2: ProjectFactory = { ...a1, paused: true };
    const hold: { set: (f: ProjectFactory) => void } = { set: () => {} };
    function Harness() {
      const [f, setF] = useState(start);
      hold.set = setF;
      return <ProjectFactoryControls project={project} factory={f} />;
    }
    const toggle = () => screen.getByRole("switch", { name: "Factory for demo" }) as HTMLInputElement;
    const unreadable = (f: ProjectFactory) => json(200, { unreadable: true, factory: { ...f, logins: ["•••"], login: "•••", priority: "•••", merge_queue: "•••" } });
    const calls = mockFetch(unreadable(a1), unreadable(a2));
    await renderApp(<Harness />);
    fireEvent.click(toggle());
    await waitFor(() => expect(toggle().checked).toBe(true));
    await waitFor(() => expect(toggle().disabled).toBe(false));
    fireEvent.click(toggle());
    await waitFor(() => expect(toggle().checked).toBe(false));
    act(() => hold.set(a1));
    expect(toggle().checked).toBe(false);
    expect(calls.map((call) => call.body)).toEqual([
      { on: true, paused: false, logins: ["bot"] },
      { on: true, paused: true, logins: ["bot"] },
    ]);
  });
});

describe("ProjectFactoryControls, one Factory switch with no pause", () => {
  const project = { id: "p1", name: "demo", repo: "https://github.com/acme/demo.git" };
  const toggle = () => screen.getByRole("switch", { name: "Factory for demo" });

  it("reads on only while the project is on and not paused", async () => {
    mockFetch();
    const { unmount } = await renderApp(<ProjectFactoryControls project={project} factory={{ on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" }} />);
    expect((toggle() as HTMLInputElement).checked).toBe(true);
    expect(screen.getByText(/^Factory o(n|ff)$/).textContent).toBe("Factory on");
    unmount();
    const off = await renderApp(<ProjectFactoryControls project={project} factory={{ on: false, logins: [], login: "", paused: false, priority: "normal" }} />);
    expect((toggle() as HTMLInputElement).checked).toBe(false);
    expect(screen.getByText(/^Factory o(n|ff)$/).textContent).toBe("Factory off");
    off.unmount();
    await renderApp(<ProjectFactoryControls project={project} factory={{ on: true, logins: ["bot"], login: "bot", paused: true, priority: "normal" }} />);
    expect((toggle() as HTMLInputElement).checked).toBe(false);
    expect(screen.getByText(/^Factory o(n|ff)$/).textContent).toBe("Factory off");
  });

  it("turns on a project that is on and paused by sending on true and paused false", async () => {
    const calls = mockFetch(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: false } }));
    await renderApp(<ProjectFactoryControls project={project} factory={{ on: true, logins: ["bot"], login: "bot", paused: true, priority: "normal" }} />);
    fireEvent.click(toggle());
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0].body).toEqual({ on: true, paused: false, logins: ["bot"] });
  });

  it("turns off by sending paused true with on left as it is", async () => {
    const calls = mockFetch(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: true } }));
    await renderApp(<ProjectFactoryControls project={project} factory={{ on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" }} />);
    fireEvent.click(toggle());
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0].body).toEqual({ on: true, paused: true, logins: ["bot"] });
    await waitFor(() => expect((toggle() as HTMLInputElement).checked).toBe(false));
  });

  it("has no Pause claims checkbox", async () => {
    mockFetch();
    await renderApp(<ProjectFactoryControls project={project} factory={{ on: true, logins: ["bot"], login: "bot", paused: true, priority: "normal" }} />);
    expect(screen.queryByLabelText("Pause claims for demo")).toBeNull();
    expect(screen.queryByRole("checkbox")).toBeNull();
    expect(document.body.textContent).not.toContain("Pause claims");
  });

  it("saves the logins of a project that is on and paused with on true and paused true", async () => {
    const calls = mockFetch(json(200, { factory: { on: true, logins: ["other"], login: "other", paused: true } }));
    await renderApp(<ProjectFactoryControls project={project} factory={{ on: true, logins: ["bot"], login: "bot", paused: true, priority: "normal" }} />);
    fireEvent.change(screen.getByLabelText("GitHub logins for demo"), { target: { value: "other" } });
    fireEvent.click(screen.getByRole("button", { name: "Save logins" }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0].body).toEqual({ on: true, paused: true, logins: ["other"] });
  });
});

describe("ProjectFactoryControls and a Vims host stored on and paused", () => {
  const project = { id: "p2", name: "foundry", repo: "https://github.com/acme/foundry.git" };
  const host = { kind: "vims" as const, on: true, paused: true, login: "ops", template: "tpl", gate_template: "gate-tpl" };
  const fleetOn: ProjectFactory = { on: true, logins: ["ops"], login: "ops", paused: false, priority: "normal" };

  it("turns the host off before saving changed logins, as the page does, so the login rule does not refuse them", async () => {
    const calls = mockFetch(json(200, { host: { ...host, on: false, paused: false } }), json(200, { factory: { ...fleetOn, logins: ["ops", "bot"] } }));
    await renderApp(<ProjectFactoryControls project={project} factory={fleetOn} host={host} />);
    fireEvent.change(screen.getByLabelText("GitHub logins for foundry"), { target: { value: "ops, bot" } });
    fireEvent.click(screen.getByRole("button", { name: "Save logins" }));
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls.map((c) => [c.url, c.body])).toEqual([
      ["/api/projects/p2/host", { kind: "vims", on: false, paused: false, template: "tpl", gate_template: "gate-tpl" }],
      ["/api/projects/p2/factory", { on: true, paused: false, logins: ["ops", "bot"] }],
    ]);
  });

  it("turns the host off before turning the factory on", async () => {
    const calls = mockFetch(json(200, { host: { ...host, on: false, paused: false } }), json(200, { factory: fleetOn }));
    await renderApp(<ProjectFactoryControls project={project} factory={{ ...fleetOn, on: false }} host={host} />);
    fireEvent.click(screen.getByRole("switch", { name: "Factory for foundry" }));
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls.map((c) => c.url)).toEqual(["/api/projects/p2/host", "/api/projects/p2/factory"]);
  });

  it("leaves the host as stored when the factory is turned off", async () => {
    const calls = mockFetch(json(200, { factory: { ...fleetOn, paused: true } }));
    await renderApp(<ProjectFactoryControls project={project} factory={fleetOn} host={host} />);
    fireEvent.click(screen.getByRole("switch", { name: "Factory for foundry" }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toEqual({ url: "/api/projects/p2/factory", method: "POST", body: { on: true, paused: true, logins: ["ops"] } });
  });

  it("sends no factory edit when turning the host off is refused, and shows the reason", async () => {
    const calls = mockFetch(json(409, { error: "the edit breaks a project rule: a reason", field: "on" }));
    await renderApp(<ProjectFactoryControls project={project} factory={fleetOn} host={host} />);
    fireEvent.change(screen.getByLabelText("GitHub logins for foundry"), { target: { value: "ops, bot" } });
    fireEvent.click(screen.getByRole("button", { name: "Save logins" }));
    await waitFor(() => expect(screen.getByRole("alert").textContent).toMatch(/a reason/));
    expect(calls.map((c) => c.url)).toEqual(["/api/projects/p2/host"]);
  });
});

describe("ProjectFactoryControls, a Vims host stored on and paused, and the Vims login alone", () => {
  const project = { id: "p2", name: "foundry", repo: "https://github.com/acme/foundry.git" };
  const host = { kind: "vims" as const, on: true, paused: true, login: "ops", template: "tpl", gate_template: "gate-tpl" };
  const fleetOff: ProjectFactory = { on: false, logins: ["ops"], login: "ops", paused: false, priority: "normal" };

  it("turns the factory on with the fleet's Vims login alone and leaves the host as stored", async () => {
    const calls = mockFetch(json(200, { factory: { ...fleetOff, on: true } }));
    await renderApp(<ProjectFactoryControls project={project} factory={fleetOff} host={host} vimsLogin="ops" />);
    fireEvent.click(screen.getByRole("switch", { name: "Factory for foundry" }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toEqual({ url: "/api/projects/p2/factory", method: "POST", body: { on: true, paused: false, logins: ["ops"] } });
  });
});

describe("ProjectFactoryControls and one login comparison", () => {
  const project = { id: "p2", name: "foundry", repo: "https://github.com/acme/foundry.git" };
  const fleetOn: ProjectFactory = { on: true, logins: ["ops"], login: "ops", paused: false, priority: "normal" };

  it("offers no Save logins for logins that differ from the saved ones only in spaces or case", async () => {
    mockFetch();
    await renderApp(<ProjectFactoryControls project={project} factory={fleetOn} />);
    fireEvent.change(screen.getByLabelText("GitHub logins for foundry"), { target: { value: " OPS " } });
    expect(screen.queryByRole("button", { name: "Save logins" })).toBeNull();
    fireEvent.change(screen.getByLabelText("GitHub logins for foundry"), { target: { value: "ops, bot" } });
    expect(screen.getByRole("button", { name: "Save logins" })).toBeDefined();
  });
});

describe("ProjectFactoryControls, on the shared switch", () => {
  const project = { id: "p1", name: "demo", repo: "https://github.com/acme/demo.git" };

  it("draws Factory for the project with the shared switch, Factory on or off beside it", async () => {
    mockFetch();
    await renderApp(<ProjectFactoryControls project={project} factory={{ on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" }} />);
    const toggle = screen.getByRole("switch", { name: "Factory for demo" }) as HTMLInputElement;
    expect(toggle.tagName).toBe("INPUT");
    expect(toggle.parentElement!.querySelector("[data-switch-track]")!.hasAttribute("data-checked")).toBe(true);
    expect(screen.getByText("Factory on")).toBeDefined();
  });
});
