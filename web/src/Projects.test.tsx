import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState, type ComponentProps } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { FactoryContext } from "./factory";
import { Modal } from "./Modal";
import { Projects } from "./Projects";
import { json, mockFetch, renderApp } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

const projects = [
  { id: "p1", name: "demo", repo: "/tmp/demo.git" },
  { id: "p2", name: "foundry", repo: "https://***@github.com/o/foundry.git" },
];

function Closable() {
  const [open, setOpen] = useState(true);
  return (
    <>
      <button type="button" onClick={() => setOpen(true)}>
        Open projects
      </button>
      <Projects open={open} onOpenChange={setOpen} projects={projects} onAdded={() => {}} />
    </>
  );
}

function show(props: Partial<ComponentProps<typeof Projects>> = {}) {
  return renderApp(<Projects open onOpenChange={() => {}} projects={projects} onAdded={() => {}} {...props} />);
}

const dialog = () => screen.getByRole("dialog", { name: "Projects" });
const nameField = () => within(dialog()).getByLabelText("Name") as HTMLInputElement;
const repoField = () => within(dialog()).getByLabelText("Repo URL") as HTMLInputElement;
const addButton = () => within(dialog()).getByRole("button", { name: "Add" }) as HTMLButtonElement;
const row = (name: string) => within(dialog()).getByRole("listitem", { name });
const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

function removeAndConfirm(name: string) {
  fireEvent.click(within(row(name)).getByRole("button", { name: `Remove ${name}` }));
  fireEvent.click(within(row(name)).getByRole("button", { name: "Remove from every machine" }));
}

function type(name: string, repo: string) {
  fireEvent.change(nameField(), { target: { value: name } });
  fireEvent.change(repoField(), { target: { value: repo } });
}

describe("Projects", () => {
  it("lists each project's name and its repo as the settings show it, each with a Remove button", async () => {
    await show();

    expect(within(row("demo")).getByText("/tmp/demo.git")).toBeDefined();
    expect(within(row("foundry")).getByText("https://***@github.com/o/foundry.git")).toBeDefined();
    expect(within(row("demo")).getByRole("button", { name: "Remove demo" })).toBeDefined();
    expect(within(row("foundry")).getByRole("button", { name: "Remove foundry" })).toBeDefined();
  });

  it("carries each project's whole name in a title, since a long one is cut short on screen", async () => {
    await show();
    expect(within(row("foundry")).getByText("foundry").getAttribute("title")).toBe("foundry");
  });

  it("opens with the keyboard in the Add form's Name, not on a project's Remove", async () => {
    await show();

    await waitFor(() => expect(document.activeElement).toBe(nameField()));
  });

  it("starts the keyboard in Name when it opens over another dialog, as it does over New task", async () => {
    function Over() {
      const [open, setOpen] = useState(false);
      return (
        <Modal open onOpenChange={() => {}} title="New task" description="Under Projects">
          <button type="button" onClick={() => setOpen(true)}>
            Projects
          </button>
          <Projects open={open} onOpenChange={setOpen} projects={projects} onAdded={() => {}} />
        </Modal>
      );
    }
    await renderApp(<Over />);
    fireEvent.click(await screen.findByRole("button", { name: "Projects" }));
    await waitFor(() => expect(document.activeElement).toBe(nameField()));
  });

  it("names each project's logins field on screen, not by its placeholder alone", async () => {
    await renderApp(
      <FactoryContext.Provider value={{}}>
        <Projects open onOpenChange={() => {}} projects={projects} onAdded={() => {}} />
      </FactoryContext.Provider>,
    );
    const field = within(row("demo")).getByRole("textbox", { name: "GitHub logins for demo" });
    expect(field.closest("label")?.textContent).toContain("GitHub logins");
  });

  it("says so when there are no projects", async () => {
    await show({ projects: [] });

    expect(within(dialog()).queryByRole("list")).toBeNull();
    expect(within(dialog()).getByText(/no projects yet/i)).toBeDefined();
  });

  it("keeps Add disabled until both a name and a repo URL are typed", async () => {
    await show();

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

  it("posts the name and repo under a new id, then clears the form and hands over the new project's id on 201", async () => {
    const calls = mockFetch(json(201, { id: "p9" }));
    const added = vi.fn();
    await show({ onAdded: added });

    type(" api ", "git@github.com:o/api.git");
    fireEvent.click(addButton());

    await waitFor(() => expect(added).toHaveBeenCalledWith("p9"));
    expect(calls).toEqual([{ url: "/api/projects", method: "POST", body: { name: "api", repo: "git@github.com:o/api.git", id: expect.stringMatching(uuid), check: true } }]);
    expect(nameField().value).toBe("");
    expect(repoField().value).toBe("");
  });

  it("sends an add again under the same id after an answer that came too late, and under a new one once the typing changes", async () => {
    const late = () => json(504, { error: "no answer from studio, the acting coordinator, in time" });
    const calls = mockFetch(late(), late(), json(201, { id: "p9" }), json(201, { id: "p10" }));
    await show();

    type("api", "/srv/api.git");
    fireEvent.click(addButton());
    await within(dialog()).findByRole("alert");
    fireEvent.click(addButton());
    await waitFor(() => expect(calls).toHaveLength(2));
    await waitFor(() => expect(addButton().disabled).toBe(false));
    fireEvent.change(nameField(), { target: { value: "api2" } });
    fireEvent.click(addButton());
    await waitFor(() => expect(nameField().value).toBe(""));
    type("web", "/srv/web.git");
    fireEvent.click(addButton());
    await waitFor(() => expect(calls).toHaveLength(4));

    const ids = calls.map((call) => (call.body as { id: string }).id);
    expect(ids[1]).toBe(ids[0]);
    expect(ids[2]).not.toBe(ids[1]);
    expect(ids[3]).not.toBe(ids[2]);
  });

  it("offers Add anyway when the daemon cannot read the repo", async () => {
    const calls = mockFetch(json(422, { error: "Foundry could not read that repo from this machine.", field: "repo" }), json(201, { id: "p9" }));
    await show();
    type("api", "o/private");
    fireEvent.click(addButton());
    fireEvent.click(await within(dialog()).findByRole("button", { name: "Add anyway" }));
    await waitFor(() => expect(nameField().value).toBe(""));
    expect(calls.map((call) => (call.body as { check?: boolean }).check)).toEqual([true, undefined]);
  });

  it("locks both fields and says it is adding while the daemon checks the repo", async () => {
    let answer: (response: Response) => void = () => {};
    vi.stubGlobal("fetch", vi.fn(() => new Promise<Response>((resolve) => (answer = resolve))));
    await show();
    type("api", "o/typo");
    fireEvent.click(addButton());
    const said = dialog().querySelector("form [aria-live=polite]")!;
    expect(said.className).not.toContain("hidden");
    await waitFor(() => expect(repoField().disabled).toBe(true));
    expect(nameField().disabled).toBe(true);
    expect(said.textContent).toBe("Adding api to the fleet…");
    answer(json(422, { error: "Foundry could not read that repo from this machine.", field: "repo" }));
    await within(dialog()).findByRole("button", { name: "Add anyway" });
    expect(repoField().disabled).toBe(false);
    expect(nameField().disabled).toBe(false);
    expect(said.isConnected && said.textContent).toBe("");
  });

  it("gives up the add when the dialog closes during the check, and picks no project", async () => {
    let asked: AbortSignal | null | undefined;
    vi.stubGlobal(
      "fetch",
      vi.fn(
        (_: string, init?: RequestInit) =>
          new Promise<Response>((_, reject) => {
            asked = init?.signal;
            asked?.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError")));
          }),
      ),
    );
    const added = vi.fn();
    function Closes() {
      const [open, setOpen] = useState(true);
      return <Projects open={open} onOpenChange={setOpen} projects={projects} onAdded={added} />;
    }
    await renderApp(<Closes />);
    type("api", "o/slow");
    fireEvent.click(addButton());
    await waitFor(() => expect(asked).toBeDefined());
    expect(asked?.aborted).toBe(false);
    fireEvent.click(within(dialog()).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(asked?.aborted).toBe(true));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(added).not.toHaveBeenCalled();
  });

  it("keeps Add disabled while the request is pending", async () => {
    let answer: (response: Response) => void = () => {};
    vi.stubGlobal("fetch", vi.fn(() => new Promise<Response>((resolve) => (answer = resolve))));
    await show();

    fireEvent.change(nameField(), { target: { value: "api" } });
    fireEvent.change(repoField(), { target: { value: "/srv/api.git" } });
    fireEvent.click(addButton());

    await waitFor(() => expect(addButton().disabled).toBe(true));
    answer(json(201, { id: "p9" }));
    await waitFor(() => expect(nameField().value).toBe(""));
  });

  it("shows a 409's error in the form and keeps what was typed", async () => {
    mockFetch(json(409, { error: 'a project named "demo" already exists' }));
    const added = vi.fn();
    await show({ onAdded: added });

    fireEvent.change(nameField(), { target: { value: "Demo" } });
    fireEvent.change(repoField(), { target: { value: "/srv/demo2.git" } });
    fireEvent.click(addButton());

    expect((await within(dialog()).findByRole("alert")).textContent).toBe('a project named "demo" already exists');
    expect(nameField().value).toBe("Demo");
    expect(repoField().value).toBe("/srv/demo2.git");
    expect(added).not.toHaveBeenCalled();
  });

  it("takes a refused add's error away as soon as the name or the repo is typed again", async () => {
    mockFetch(json(409, { error: 'a project named "demo" already exists' }));
    await show();
    fireEvent.change(nameField(), { target: { value: "demo" } });
    fireEvent.change(repoField(), { target: { value: "/srv/demo2.git" } });
    fireEvent.click(addButton());
    await within(dialog()).findByRole("alert");
    fireEvent.change(nameField(), { target: { value: "demo2" } });
    await waitFor(() => expect(within(dialog()).queryByRole("alert")).toBeNull());
  });

  it("clears a refused add's error when the next add goes through", async () => {
    mockFetch(json(409, { error: 'a project named "demo" already exists' }), json(201, { id: "p9" }));
    await show();

    fireEvent.change(nameField(), { target: { value: "demo" } });
    fireEvent.change(repoField(), { target: { value: "/srv/demo2.git" } });
    fireEvent.click(addButton());
    await within(dialog()).findByRole("alert");
    fireEvent.change(nameField(), { target: { value: "demo2" } });
    fireEvent.click(addButton());

    await waitFor(() => expect(nameField().value).toBe(""));
    expect(within(dialog()).queryByRole("alert")).toBeNull();
  });

  it("shows a 422's error in the form and keeps what was typed", async () => {
    mockFetch(json(422, { error: "a repo URL holds no spaces, tabs, line breaks or NULs" }));
    await show();

    fireEvent.change(nameField(), { target: { value: "api" } });
    fireEvent.change(repoField(), { target: { value: "/srv/my repo.git" } });
    fireEvent.click(addButton());

    expect((await within(dialog()).findByRole("alert")).textContent).toMatch(/no spaces/);
    expect(repoField().value).toBe("/srv/my repo.git");
  });

  it("asks once more before it removes, and sends nothing when cancelled", async () => {
    const calls = mockFetch();
    await show();

    fireEvent.click(within(row("foundry")).getByRole("button", { name: "Remove foundry" }));
    expect(within(row("foundry")).getByRole("button", { name: "Remove from every machine" })).toBeDefined();
    expect(within(row("demo")).queryByRole("button", { name: "Remove from every machine" })).toBeNull();
    fireEvent.click(within(row("foundry")).getByRole("button", { name: "Cancel" }));

    expect(within(row("foundry")).getByRole("button", { name: "Remove foundry" })).toBeDefined();
    expect(calls).toEqual([]);
  });

  it("backs out of the remove question on Escape and keeps the dialog open", async () => {
    await renderApp(<Closable />);
    fireEvent.click(within(row("demo")).getByRole("button", { name: "Remove demo" }));
    fireEvent.keyDown(within(row("demo")).getByRole("button", { name: "Remove from every machine" }), { key: "Escape" });
    expect(within(row("demo")).queryByRole("button", { name: "Remove from every machine" })).toBeNull();
    expect(within(row("demo")).getByRole("button", { name: "Remove demo" })).toBeDefined();
    fireEvent.keyDown(nameField(), { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Projects" })).toBeNull());
  });

  it("posts a remove for that project once confirmed", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }));
    await show();

    removeAndConfirm("foundry");

    await waitFor(() => expect(calls).toEqual([{ url: "/api/projects/p2/remove", method: "POST", body: undefined }]));
  });

  it("shows a 409 from Remove beside that project", async () => {
    mockFetch(json(409, { error: 'foundry still has live workspaces: "fix login" on studio; archive them first' }));
    await show();

    removeAndConfirm("foundry");

    expect((await within(row("foundry")).findByRole("alert")).textContent).toMatch(/fix login/);
    expect(within(row("demo")).queryByRole("alert")).toBeNull();
  });

  it("closing clears what was typed and every refusal", async () => {
    mockFetch(json(409, { error: 'a project named "demo" already exists' }), json(409, { error: "foundry still has live workspaces" }));
    await renderApp(<Closable />);

    type("demo", "/srv/demo2.git");
    fireEvent.click(addButton());
    await within(dialog()).findByRole("alert");
    removeAndConfirm("foundry");
    await within(row("foundry")).findByRole("alert");
    fireEvent.click(within(dialog()).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    fireEvent.click(screen.getByRole("button", { name: "Open projects" }));

    expect(nameField().value).toBe("");
    expect(repoField().value).toBe("");
    expect(within(dialog()).queryByRole("alert")).toBeNull();
  });

  it("shows each row's factory switch and login as the context holds them, and sends the whole value on a change", async () => {
    const calls = mockFetch(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: true, priority: "normal" } }));
    await renderApp(
      <FactoryContext.Provider value={{ p1: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" } }}>
        <Projects open onOpenChange={() => {}} projects={projects} onAdded={() => {}} />
      </FactoryContext.Provider>,
    );
    const first = row("demo");
    expect((within(first).getByRole("switch", { name: "Factory for demo" }) as HTMLInputElement).checked).toBe(true);
    expect((within(first).getByLabelText("GitHub logins for demo") as HTMLInputElement).value).toBe("bot");
    expect((within(row("foundry")).getByRole("switch", { name: "Factory for foundry" }) as HTMLInputElement).checked).toBe(false);

    fireEvent.click(within(first).getByRole("switch", { name: "Factory for demo" }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toEqual({ url: "/api/projects/p1/factory", method: "POST", body: { on: true, paused: true, logins: ["bot"] } });
  });

  it("reads a project that is on and paused as off, has no Pause claims checkbox and no Overflow to Vims switch, and saves its logins with on and paused left as they are", async () => {
    const calls = mockFetch(json(200, { factory: { on: true, logins: ["ops"], login: "ops", paused: true, priority: "normal" } }));
    await renderApp(
      <FactoryContext.Provider value={{ p1: { on: true, logins: ["bot"], login: "bot", paused: true, priority: "normal" } }}>
        <Projects open onOpenChange={() => {}} projects={projects} onAdded={() => {}} />
      </FactoryContext.Provider>,
    );
    const first = row("demo");
    const toggle = within(first).getByRole("switch", { name: "Factory for demo" });
    expect((toggle as HTMLInputElement).checked).toBe(false);
    expect(within(first).getByText(/^Factory o(n|ff)$/).textContent).toBe("Factory off");
    expect(within(dialog()).queryByLabelText("Pause claims for demo")).toBeNull();
    expect(within(dialog()).queryByRole("checkbox")).toBeNull();
    expect(within(dialog()).queryByRole("switch", { name: /Overflow to Vims/ })).toBeNull();
    fireEvent.change(within(first).getByLabelText("GitHub logins for demo"), { target: { value: "ops" } });
    fireEvent.click(within(first).getByRole("button", { name: "Save logins" }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toEqual({ url: "/api/projects/p1/factory", method: "POST", body: { on: true, paused: true, logins: ["ops"] } });
  });

  it("passes each project's Vims host to its row, so a host stored on and paused is turned off before changed logins are saved", async () => {
    const host = { kind: "vims" as const, on: true, paused: true, login: "ops", template: "tpl", gate_template: "gate-tpl" };
    const calls = mockFetch(json(200, { host: { ...host, on: false, paused: false } }), json(200, { factory: { on: true, logins: ["ops", "bot"], login: "ops", paused: false, priority: "normal" } }));
    await renderApp(
      <FactoryContext.Provider value={{ p2: { on: true, logins: ["ops"], login: "ops", paused: false, priority: "normal" } }}>
        <Projects open onOpenChange={() => {}} projects={projects} onAdded={() => {}} hosts={{ p2: host }} />
      </FactoryContext.Provider>,
    );
    fireEvent.change(within(row("foundry")).getByLabelText("GitHub logins for foundry"), { target: { value: "ops, bot" } });
    fireEvent.click(within(row("foundry")).getByRole("button", { name: "Save logins" }));
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls.map((c) => c.url)).toEqual(["/api/projects/p2/host", "/api/projects/p2/factory"]);
  });

  it("passes the fleet's Vims login to each row, so turning a project on with that login alone leaves its paused host as stored", async () => {
    const host = { kind: "vims" as const, on: true, paused: true, login: "ops", template: "tpl", gate_template: "gate-tpl" };
    const calls = mockFetch(json(200, { factory: { on: true, logins: ["ops"], login: "ops", paused: false, priority: "normal" } }));
    await renderApp(
      <FactoryContext.Provider value={{ p2: { on: false, logins: ["ops"], login: "ops", paused: false, priority: "normal" } }}>
        <Projects open onOpenChange={() => {}} projects={projects} onAdded={() => {}} hosts={{ p2: host }} vimsLogin="ops" />
      </FactoryContext.Provider>,
    );
    fireEvent.click(within(row("foundry")).getByRole("switch", { name: "Factory for foundry" }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls.map((c) => c.url)).toEqual(["/api/projects/p2/factory"]);
  });

  it("offers no factory controls before the settings arrive, so nothing is sent from a guess, and fetches nothing on open", async () => {
    const calls = mockFetch();
    await show();
    expect(within(row("demo")).queryByRole("switch", { name: "Factory for demo" })).toBeNull();
    expect(within(row("demo")).queryByLabelText("Pause claims for demo")).toBeNull();
    expect(within(row("demo")).getByText(/factory setting shows once the daemon's settings arrive/i)).toBeDefined();
    expect(calls).toHaveLength(0);
  });

  it("shows a project the settings hold no factory setting for as off, once they arrive", async () => {
    mockFetch();
    await renderApp(
      <FactoryContext.Provider value={{}}>
        <Projects open onOpenChange={() => {}} projects={projects} onAdded={() => {}} />
      </FactoryContext.Provider>,
    );
    expect((within(row("demo")).getByRole("switch", { name: "Factory for demo" }) as HTMLInputElement).checked).toBe(false);
  });
});
