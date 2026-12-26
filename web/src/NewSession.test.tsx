import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { NewSession } from "./NewSession";
import { emptyState } from "./fleet";
import type { AccountRecord } from "./generated/wire";
import { FakeSocket, json, mockFetch, renderApp, withFleet } from "./test-utils";

vi.mock("@xterm/xterm", () => ({
  Terminal: class {
    cols = 80;
    rows = 24;
    loadAddon() {}
    open() {}
    focus() {}
    reset() {}
    write() {}
    onData() {
      return { dispose() {} };
    }
    onResize() {
      return { dispose() {} };
    }
    onWriteParsed() {
      return { dispose() {} };
    }
    onScroll() {
      return { dispose() {} };
    }
    buffer = { active: { length: 1, viewportY: 0, baseY: 0, cursorY: 0, getLine: () => undefined } };
    registerLinkProvider() {
      return { dispose() {} };
    }
    registerMarker() {
      return { dispose() {} };
    }
    registerDecoration() {
      return { dispose() {} };
    }
    scrollToLine() {}
    dispose() {}
  },
}));
vi.mock("@xterm/addon-fit", () => ({ FitAddon: class { fit() {} } }));
vi.mock("@xterm/addon-webgl", () => ({ WebglAddon: class { onContextLoss() {} dispose() {} } }));

afterEach(() => vi.unstubAllGlobals());

describe("NewSession", () => {
  it("opens with the keyboard in the first prompt, not on the model, and Start as the form's one action", async () => {
    await renderApp(<NewSession workspace="w1" project="acme-web" branch="main" machine={{ id: "m1", name: "foundry-w4" }} />);

    fireEvent.click(await screen.findByRole("button", { name: "New session" }));
    const dialog = await screen.findByRole("dialog");
    await waitFor(() => expect(document.activeElement).toBe(within(dialog).getByLabelText("Prompt")));
    expect(within(dialog).getByRole("heading", { name: "New session" })).toBeDefined();
    expect(within(dialog).getByRole("button", { name: "Start session" }).className).toContain("bg-(--set-accent)");
  });

  it("starts a session in the workspace with the model picked, then closes", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    await renderApp(<NewSession workspace="w1" project="acme-web" branch="main" machine={{ id: "m1", name: "foundry-w4" }} />);

    fireEvent.click(await screen.findByRole("button", { name: "New session" }));
    const dialog = await screen.findByRole("dialog");
    fireEvent.click(within(dialog).getByRole("button", { name: /Claude · opus/ }));
    fireEvent.click(within(await screen.findByTestId("model-picker-popover")).getByRole("button", { name: "sonnet" }));
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start session" }));

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls).toEqual([{ url: "/api/workspaces/w1/sessions", method: "POST", body: { model: "sonnet" } }]);
  });

  it("starts the session on the first prompt written, Ctrl+Enter in it starting", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    await renderApp(<NewSession workspace="w1" project="acme-web" branch="main" machine={{ id: "m1", name: "foundry-w4" }} />);

    fireEvent.click(await screen.findByRole("button", { name: "New session" }));
    const dialog = await screen.findByRole("dialog");
    const prompt = within(dialog).getByLabelText("Prompt");
    fireEvent.change(prompt, { target: { value: "Find why login redirects twice" } });
    fireEvent.keyDown(prompt, { key: "Enter", ctrlKey: true });

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls).toEqual([{ url: "/api/workspaces/w1/sessions", method: "POST", body: { model: "opus", prompt: "Find why login redirects twice" } }]);
  });

  it("keeps the dialog open with the daemon's words, naming the workspace, when the session is refused", async () => {
    mockFetch(json(500, { error: "set FOUNDRY_GATEWAY_URL" }));
    await renderApp(<NewSession workspace="w1" name="fix-login" project="acme-web" branch="main" machine={{ id: "m1", name: "foundry-w4" }} />);

    fireEvent.click(await screen.findByRole("button", { name: "New session" }));
    const dialog = await screen.findByRole("dialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "Start session" }));

    expect((await within(dialog).findByRole("alert")).textContent).toBe("Could not start a session in fix-login: set FOUNDRY_GATEWAY_URL.");
    expect(screen.getByRole("dialog")).toBeDefined();
  });

  it("is a fresh dialog when reopened after a refusal", async () => {
    mockFetch(json(500, { error: "set FOUNDRY_GATEWAY_URL" }));
    await renderApp(<NewSession workspace="w1" project="acme-web" branch="main" machine={{ id: "m1", name: "foundry-w4" }} />);

    fireEvent.click(await screen.findByRole("button", { name: "New session" }));
    fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Start session" }));
    await screen.findByRole("alert");
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    fireEvent.click(screen.getByRole("button", { name: "New session" }));
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("stays open when reopened before a cancelled start lands", async () => {
    let answer: (response: Response) => void = () => {};
    vi.stubGlobal(
      "fetch",
      vi.fn(() => new Promise<Response>((resolve) => (answer = resolve))),
    );
    await renderApp(<NewSession workspace="w1" project="acme-web" branch="main" machine={{ id: "m1", name: "foundry-w4" }} />);

    fireEvent.click(await screen.findByRole("button", { name: "New session" }));
    fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Start session" }));
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    fireEvent.click(screen.getByRole("button", { name: "New session" }));
    answer(json(201, { id: "s2" }));
    await new Promise((resolve) => setTimeout(resolve, 20));

    expect(screen.getByRole("dialog")).toBeDefined();
  });
});


describe("attached files", () => {
  const MB = 1024 * 1024;
  const named = (name: string) => new File(["x"], name, { type: "text/plain" });
  const sized = (name: string, size: number) => {
    const file = new File(["x"], name);
    Object.defineProperty(file, "size", { value: size });
    return file;
  };
  const sent = (name: string) => json(201, { path: `/kept/${name}` });
  const open = async () => {
    fireEvent.click(await screen.findByRole("button", { name: "New session" }));
    return screen.findByRole("dialog");
  };
  const pick = (dialog: HTMLElement, ...files: File[]) => fireEvent.change(within(dialog).getByLabelText("Attach files"), { target: { files } });
  const chips = (dialog: HTMLElement) => within(dialog).queryAllByRole("listitem").map((li) => li.textContent);
  const paste = (box: HTMLElement, files: File[], text = "") => fireEvent.paste(box, { clipboardData: { files, getData: () => text } });

  it("puts the keyboard on Attach files when the last attached file is removed", async () => {
    await renderApp(<NewSession workspace="w1" project="acme-web" branch="main" machine={{ id: "m1", name: "foundry-w4" }} />);
    const dialog = await open();
    pick(dialog, named("shot.txt"));
    const remove = within(dialog).getByRole("button", { name: "Remove shot.txt" });
    remove.focus();
    fireEvent.click(remove);
    expect(document.activeElement).toBe(within(dialog).getByLabelText("Attach files"));
  });

  it("sends a picked file before the session and starts it on the prompt and the file's path", async () => {
    const calls = mockFetch(sent("shot.txt"), json(201, { id: "s2" }));
    await renderApp(<NewSession workspace="w1" project="acme-web" branch="main" machine={{ id: "m1", name: "foundry-w4" }} />);
    const dialog = await open();
    const file = named("shot.txt");
    pick(dialog, file);
    expect((within(dialog).getByLabelText("Attach files") as HTMLInputElement).value).toBe("");
    expect(within(dialog).getByRole("list", { name: "Attached files" })).toBeDefined();
    fireEvent.change(within(dialog).getByLabelText("Prompt"), { target: { value: "Why is this broken?" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start session" }));

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls).toEqual([
      { url: "/api/workspaces/w1/files?name=shot.txt", method: "POST", body: file },
      { url: "/api/workspaces/w1/sessions", method: "POST", body: { model: "opus", prompt: "Why is this broken?\n\n/kept/shot.txt" } },
    ]);
  });

  it("adds a pasted file as a chip and puts no text in the box, and pastes text as before when no file is on the clipboard", async () => {
    mockFetch();
    await renderApp(<NewSession workspace="w1" project="acme-web" branch="main" machine={{ id: "m1", name: "foundry-w4" }} />);
    const dialog = await open();
    const box = within(dialog).getByLabelText("Prompt") as HTMLTextAreaElement;

    expect(paste(box, [named("log.txt")])).toBe(false);
    expect(chips(dialog)).toHaveLength(1);
    expect(chips(dialog)[0]).toContain("log.txt");
    expect(box.value).toBe("");
    expect(paste(box, [], "some words")).toBe(true);
    expect(chips(dialog)).toHaveLength(1);
  });

  it("starts on the paths alone, in order, when no prompt is written", async () => {
    const calls = mockFetch(sent("a.txt"), sent("b.txt"), json(201, { id: "s2" }));
    await renderApp(<NewSession workspace="w1" project="acme-web" branch="main" machine={{ id: "m1", name: "foundry-w4" }} />);
    const dialog = await open();
    pick(dialog, named("a.txt"), named("b.txt"));
    const start = within(dialog).getByRole("button", { name: "Start session" }) as HTMLButtonElement;
    expect(start.disabled).toBe(false);
    fireEvent.click(start);

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls.map((call) => call.url)).toEqual(["/api/workspaces/w1/files?name=a.txt", "/api/workspaces/w1/files?name=b.txt", "/api/workspaces/w1/sessions"]);
    expect(calls[2].body).toEqual({ model: "opus", prompt: "/kept/a.txt /kept/b.txt" });
  });

  it("starts no session when a file cannot be sent, keeps the prompt and files, and sends every file again on the next Start", async () => {
    const calls = mockFetch(sent("a.txt"), json(413, { error: "file is over the 4 MB carry limit." }));
    await renderApp(<NewSession workspace="w1" project="acme-web" branch="main" machine={{ id: "m1", name: "foundry-w4" }} />);
    const dialog = await open();
    pick(dialog, named("a.txt"), named("b.txt"));
    fireEvent.change(within(dialog).getByLabelText("Prompt"), { target: { value: "Look" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start session" }));

    expect((await within(dialog).findByRole("alert")).textContent).toBe("b.txt could not be sent: file is over the 4 MB carry limit. The session did not start.");
    expect(calls.map((call) => call.url)).toEqual(["/api/workspaces/w1/files?name=a.txt", "/api/workspaces/w1/files?name=b.txt"]);
    expect((within(dialog).getByLabelText("Prompt") as HTMLTextAreaElement).value).toBe("Look");
    expect(chips(dialog)).toHaveLength(2);

    const again = mockFetch(sent("a.txt"), sent("b.txt"), json(201, { id: "s2" }));
    fireEvent.click(within(dialog).getByRole("button", { name: "Start session" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(again.map((call) => call.url)).toEqual(["/api/workspaces/w1/files?name=a.txt", "/api/workspaces/w1/files?name=b.txt", "/api/workspaces/w1/sessions"]);
    expect(again[2].body).toEqual({ model: "opus", prompt: "Look\n\n/kept/a.txt /kept/b.txt" });
  });

  it("keeps the prompt and files and says the daemon's words when the session is refused after the files were sent", async () => {
    mockFetch(sent("a.txt"), json(500, { error: "set FOUNDRY_GATEWAY_URL" }));
    await renderApp(<NewSession workspace="w1" project="acme-web" branch="main" machine={{ id: "m1", name: "foundry-w4" }} />);
    const dialog = await open();
    pick(dialog, named("a.txt"));
    fireEvent.change(within(dialog).getByLabelText("Prompt"), { target: { value: "Look" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start session" }));

    expect((await within(dialog).findByRole("alert")).textContent).toBe("Could not start a session in acme-web: set FOUNDRY_GATEWAY_URL.");
    expect((within(dialog).getByLabelText("Prompt") as HTMLTextAreaElement).value).toBe("Look");
    expect(chips(dialog)).toHaveLength(1);
    expect(chips(dialog)[0]).toContain("a.txt");
  });

  it("sends only the files whose chips are left", async () => {
    const calls = mockFetch(sent("b.txt"), json(201, { id: "s2" }));
    await renderApp(<NewSession workspace="w1" project="acme-web" branch="main" machine={{ id: "m1", name: "foundry-w4" }} />);
    const dialog = await open();
    pick(dialog, named("a.txt"), named("b.txt"));
    fireEvent.click(within(dialog).getByRole("button", { name: "Remove a.txt" }));
    expect(chips(dialog)).toHaveLength(1);
    expect(chips(dialog)[0]).toContain("b.txt");
    fireEvent.click(within(dialog).getByRole("button", { name: "Start session" }));

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls.map((call) => call.url)).toEqual(["/api/workspaces/w1/files?name=b.txt", "/api/workspaces/w1/sessions"]);
    expect(calls[1].body).toEqual({ model: "opus", prompt: "/kept/b.txt" });
  });

  it("refuses a file over the limit and an eleventh file, saying why, and keeps the rest", async () => {
    mockFetch();
    await renderApp(<NewSession workspace="w1" project="acme-web" branch="main" machine={{ id: "m1", name: "foundry-w4" }} />);
    const dialog = await open();
    pick(dialog, sized("video.mov", 25 * MB + 1), named("ok.txt"));
    expect(within(dialog).getByRole("alert").textContent).toBe("video.mov is over 25 MB");
    expect(chips(dialog)).toHaveLength(1);
    pick(dialog, ...Array.from({ length: 10 }, (_, i) => named(`n${i}.txt`)));
    expect(within(dialog).getByRole("alert").textContent).toBe("At most 10 files. Left out n9.txt.");
    expect(chips(dialog)).toHaveLength(10);
    fireEvent.click(within(dialog).getByRole("button", { name: "Remove n0.txt" }));
    expect(within(dialog).queryByRole("alert")).toBeNull();
  });

  it("takes no file and lets no chip go while starting", async () => {
    let answer: (response: Response) => void = () => {};
    vi.stubGlobal(
      "fetch",
      vi.fn(() => new Promise<Response>((resolve) => (answer = resolve))),
    );
    await renderApp(<NewSession workspace="w1" project="acme-web" branch="main" machine={{ id: "m1", name: "foundry-w4" }} />);
    const dialog = await open();
    pick(dialog, named("a.txt"));
    fireEvent.click(within(dialog).getByRole("button", { name: "Start session" }));

    await waitFor(() => expect((within(dialog).getByLabelText("Attach files") as HTMLInputElement).disabled).toBe(true));
    expect((within(dialog).getByRole("button", { name: "Remove a.txt" }) as HTMLButtonElement).disabled).toBe(true);
    expect(paste(within(dialog).getByLabelText("Prompt"), [named("late.txt")])).toBe(true);
    expect(chips(dialog)).toHaveLength(1);
    answer(json(201, { path: "/kept/a.txt" }));
  });

  it("holds the prompt read-only while starting, keeping the keyboard in it, and hands it back when the start is refused", async () => {
    let answer: (response: Response) => void = () => {};
    vi.stubGlobal(
      "fetch",
      vi.fn(() => new Promise<Response>((resolve) => (answer = resolve))),
    );
    await renderApp(<NewSession workspace="w1" project="acme-web" branch="main" machine={{ id: "m1", name: "foundry-w4" }} />);
    const dialog = await open();
    const prompt = within(dialog).getByLabelText("Prompt") as HTMLTextAreaElement;
    expect(prompt.readOnly).toBe(false);
    prompt.focus();
    fireEvent.click(within(dialog).getByRole("button", { name: "Start session" }));
    prompt.focus();

    await waitFor(() => expect(prompt.readOnly).toBe(true));
    expect(prompt.disabled).toBe(false);
    expect(document.activeElement).toBe(prompt);
    answer(json(422, { error: "no" }));
    await waitFor(() => expect(prompt.readOnly).toBe(false));
  });

  it("starts no session when cancelled while a file is being sent", async () => {
    let answer: (response: Response) => void = () => {};
    const fetched = vi.fn<(url: string, init?: RequestInit) => Promise<Response>>((url) => (url.endsWith("/sessions") ? Promise.resolve(json(201, { id: "s2" })) : new Promise<Response>((resolve) => (answer = resolve))));
    vi.stubGlobal("fetch", fetched);
    const started = vi.fn();
    await renderApp(<NewSession workspace="w1" project="acme-web" branch="main" machine={{ id: "m1", name: "foundry-w4" }} onStarted={started} />);
    const dialog = await open();
    pick(dialog, named("a.txt"), named("b.txt"));
    fireEvent.click(within(dialog).getByRole("button", { name: "Start session" }));
    await waitFor(() => expect(fetched).toHaveBeenCalledTimes(1));
    expect(fetched.mock.calls[0][1]?.signal?.aborted).toBe(false);

    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(fetched.mock.calls[0][1]?.signal?.aborted).toBe(true);
    answer(json(201, { path: "/kept/a.txt" }));
    await new Promise((resolve) => setTimeout(resolve, 20));

    expect(fetched.mock.calls.map(([url]) => url)).toEqual(["/api/workspaces/w1/files?name=a.txt"]);
    expect(started).not.toHaveBeenCalled();
  });

  it("sends the files once when Cmd+Enter is pressed again while they are being sent", async () => {
    let answer: (response: Response) => void = () => {};
    const fetched = vi.fn((url: string) => (url.endsWith("/sessions") ? Promise.resolve(json(201, { id: "s2" })) : new Promise<Response>((resolve) => (answer = resolve))));
    vi.stubGlobal("fetch", fetched);
    await renderApp(<NewSession workspace="w1" project="acme-web" branch="main" machine={{ id: "m1", name: "foundry-w4" }} />);
    const dialog = await open();
    pick(dialog, named("a.txt"));
    const prompt = within(dialog).getByRole("textbox", { name: "Prompt" });
    fireEvent.keyDown(prompt, { key: "Enter", metaKey: true });
    await waitFor(() => expect(fetched).toHaveBeenCalledTimes(1));

    fireEvent.keyDown(prompt, { key: "Enter", metaKey: true });
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    answer(json(201, { path: "/kept/a.txt" }));
    await new Promise((resolve) => setTimeout(resolve, 20));

    expect(fetched.mock.calls.map(([url]) => url)).toEqual(["/api/workspaces/w1/files?name=a.txt"]);
  });

  it("drops the files when closed and reopened", async () => {
    mockFetch();
    await renderApp(<NewSession workspace="w1" project="acme-web" branch="main" machine={{ id: "m1", name: "foundry-w4" }} />);
    const dialog = await open();
    pick(dialog, named("a.txt"), sized("video.mov", 25 * MB + 1));
    expect(within(dialog).getByRole("alert")).toBeDefined();
    fireEvent.change(within(dialog).getByLabelText("Prompt"), { target: { value: "Look" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    const again = await open();
    expect(within(again).queryByRole("list", { name: "Attached files" })).toBeNull();
    expect((within(again).getByLabelText("Prompt") as HTMLTextAreaElement).value).toBe("");
    expect(within(again).queryByRole("alert")).toBeNull();
  });
});

const record = (owner: string, identity: string, status: AccountRecord["status"]): AccountRecord => ({
  id: `${owner}-${identity}`,
  owner,
  provider: "claude",
  identity: `acme/${identity}`,
  email: identity,
  directory: `/accounts/${identity}`,
  status,
});

function fleet(over: { defaults?: { provider: string; model: string; effort: string }; gateway?: "stored" | "install" | "none" } = {}) {
  return {
    ...emptyState,
    synced: true,
    settings: {
      ...emptyState.settings,
      accounts: {
        providers: { claude: { order: ["acme/alex@acme.dev", "acme/alex.personal@gmail.com", "acme/ci@acme.dev", "acme/old@example.com"], disabled: ["acme/old@example.com"] } },
        ...(over.defaults ? { defaults: over.defaults } : {}),
      },
    },
    accounts: [
      record("m1", "alex@acme.dev", "ready"),
      record("m2", "alex@acme.dev", "ready"),
      record("m1", "alex.personal@gmail.com", "at_limit"),
      record("m2", "ci@acme.dev", "signed_out"),
      record("m1", "old@example.com", "ready"),
    ],
    held: { m1: { logins: [], skill: true, default: null, gateway: over.gateway ? { key: true, management: false, url: over.gateway } : null, vims: null } },
  };
}

const defaults = { provider: "claude", model: "opus", effort: "high" };

async function openServed(state = fleet({ defaults }), here?: string) {
  await renderApp(withFleet(<NewSession workspace="w1" project="acme-web" branch="main" machine={{ id: "m1", name: "foundry-w4" }} />, { state, here }));
  fireEvent.click(await screen.findByRole("button", { name: "New session" }));
  return screen.findByRole("dialog");
}

const openWith = openServed;

const triggerOf = (dialog: HTMLElement) => within(dialog).getByRole("button", { name: /^Claude · / });

async function picker(dialog: HTMLElement) {
  fireEvent.click(triggerOf(dialog));
  return within(await screen.findByTestId("model-picker-popover"));
}

async function accountMenu(dialog: HTMLElement) {
  fireEvent.pointerDown(within(dialog).getByRole("button", { name: /^Account/ }), { button: 0, ctrlKey: false });
  return within(await screen.findByTestId("account-menu"));
}

const models = (popover: ReturnType<typeof within>) => within(popover.getByRole("group", { name: "Models" })).getAllByRole("button");

const effortOf = (popover: ReturnType<typeof within>) => popover.getByRole("combobox", { name: "Effort" }) as HTMLSelectElement;

const pickEffort = (popover: ReturnType<typeof within>, effort: string) => fireEvent.change(effortOf(popover), { target: { value: effort } });

const efforts = (popover: ReturnType<typeof within>) => [...effortOf(popover).options].map((o) => o.textContent);

const start = (dialog: HTMLElement) => fireEvent.click(within(dialog).getByRole("button", { name: "Start session" }));

describe("the header", () => {
  it("shows the project, branch and machine, and the title New session", async () => {
    const dialog = await openWith();
    expect(dialog.getAttribute("data-testid")).toBe("new-session-dialog");
    expect(within(dialog).getByText("Workspace")).toBeDefined();
    expect(within(dialog).getByText("acme-web · main · foundry-w4")).toBeDefined();
    expect(within(dialog).getByLabelText("Prompt")).toBe(document.activeElement);
  });

  it("lets the body shrink and scroll so the footer stays on a short screen", async () => {
    const dialog = await openWith();
    const body = within(dialog).getByLabelText("Prompt").closest(".overflow-y-auto")!;
    expect(body.className.split(" ")).toContain("min-h-0");
    expect(body.className.split(" ")).not.toContain("shrink-0");
    expect(body.parentElement!.className.split(" ")).toContain("min-h-0");
  });

  it("names Ctrl or Cmd Enter as the Prompt's shortcut to start", async () => {
    const dialog = await openWith();
    expect(within(dialog).getByLabelText("Prompt").getAttribute("aria-keyshortcuts")).toMatch(/^(Control|Meta)\+Enter$/);
  });

  it("drops the parts it was not given", async () => {
    await renderApp(<NewSession workspace="w1" project="acme-web" branch="" />);
    fireEvent.click(await screen.findByRole("button", { name: "New session" }));
    expect(within(await screen.findByRole("dialog")).getByText("acme-web")).toBeDefined();
  });
});

describe("the model picker", () => {
  it("stacks the provider over the models on a phone, and lets the search, the models and the efforts take the popover's width", async () => {
    const popover = await picker(await openWith());
    const classes = (el: Element) => el.className.split(" ");
    const box = screen.getByTestId("model-picker-popover");
    expect(classes(box)).toContain("max-md:flex-col");
    const provider = popover.getByTestId("provider").parentElement!;
    expect(classes(provider)).toEqual(expect.arrayContaining(["max-md:h-auto", "max-md:w-[calc(100%-12px)]", "max-md:border-r-0", "max-md:border-b"]));
    expect(classes(provider.nextElementSibling!)).toContain("max-md:w-full");
    const fillsItsColumn = (el: Element) => {
      expect(classes(el)).toContain("w-full");
      expect(classes(el).filter((c) => c === "box-content" || /^(max-md:)?[wh]-\[/.test(c))).toEqual([]);
    };
    const search = popover.getByLabelText("Search models").parentElement!;
    fillsItsColumn(search);
    fillsItsColumn(search.parentElement!);
    fillsItsColumn(effortOf(popover).parentElement!);
  });

  it("reads Provider · model · effort, on the shared default model, with auto for an effort not picked on a machine not known to take one", async () => {
    const dialog = await openWith(fleet({ defaults: { provider: "claude", model: "sonnet", effort: "max" } }));
    expect(triggerOf(dialog).textContent).toBe("Claude · sonnet · auto");
    const popover = await picker(dialog);
    expect(effortOf(popover).value).toBe("");
    expect(effortOf(popover).selectedOptions[0].textContent).toBe("auto");
  });

  it("reads Claude · opus · auto with no settings at all", async () => {
    await renderApp(<NewSession workspace="w1" project="acme-web" branch="main" />);
    fireEvent.click(await screen.findByRole("button", { name: "New session" }));
    expect(triggerOf(await screen.findByRole("dialog")).textContent).toBe("Claude · opus · auto");
  });

  it("shows the effort picked on the trigger and checks it, on a machine that takes one", async () => {
    const dialog = await openWith(fleet({ defaults }), "m1");
    const popover = await picker(dialog);
    pickEffort(popover, "low");
    expect(triggerOf(dialog).textContent).toBe("Claude · opus · low");
    expect(effortOf(popover).value).toBe("low");
  });

  it("opens with only the Claude rail item, the catalogue, search, a custom row and the efforts", async () => {
    const dialog = await openWith();
    const popover = await picker(dialog);
    expect(popover.getAllByTestId("provider").map((p) => p.textContent)).toEqual(["Claude"]);
    expect(popover.getByRole("textbox", { name: "Search models" }).getAttribute("placeholder")).toBe("Search models");
    expect(within(popover.getByRole("group", { name: "Models" })).queryAllByRole("option")).toEqual([]);
    expect(popover.queryByRole("listbox")).toBeNull();
    expect(models(popover).map((o) => o.textContent)).toEqual(["opus", "sonnet", "haiku", "fable", "claude-opus-5-6", "claude-opus-5-5", "claude-sonnet-5-6", "claude-sonnet-5-5", "claude-haiku-5-5", "claude-haiku-4-5-20251001", "claude-fable-5-2", "claude-fable-5-1"]);
    expect(models(popover).filter((o) => o.getAttribute("aria-pressed") === "true").map((o) => o.textContent)).toEqual(["opus"]);
    expect(popover.getByRole("button", { name: "Custom model…" })).toBeDefined();
    expect(efforts(popover)).toEqual(["auto", "low", "medium", "high", "xhigh", "max"]);
  });

  it("filters the catalogue by the search text", async () => {
    const dialog = await openWith();
    const popover = await picker(dialog);
    fireEvent.change(popover.getByRole("textbox", { name: "Search models" }), { target: { value: "SON" } });
    expect(models(popover).map((o) => o.textContent)).toEqual(["sonnet", "claude-sonnet-5-6", "claude-sonnet-5-5"]);
  });

  it("takes a custom model typed in the row on Enter", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const dialog = await openWith();
    const popover = await picker(dialog);
    fireEvent.click(popover.getByRole("button", { name: "Custom model…" }));
    const input = popover.getByRole("textbox", { name: "Custom model" });
    fireEvent.change(input, { target: { value: "claude-opus-4-1" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(triggerOf(dialog).textContent).toBe("Claude · claude-opus-4-1 · auto");
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
    await waitFor(() => expect(screen.queryByTestId("model-picker-popover")).toBeNull());
    start(dialog);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls[0].body).toEqual({ model: "claude-opus-4-1" });
  });

  it("sends the model and effort picked, on a machine that takes one", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const dialog = await openWith(fleet({ defaults }), "m1");
    const popover = await picker(dialog);
    fireEvent.click(popover.getByRole("button", { name: "haiku" }));
    pickEffort(popover, "xhigh");
    expect(triggerOf(dialog).textContent).toBe("Claude · haiku · xhigh");
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
    await waitFor(() => expect(screen.queryByTestId("model-picker-popover")).toBeNull());
    start(dialog);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls).toEqual([{ url: "/api/workspaces/w1/sessions", method: "POST", body: { model: "haiku", effort: "xhigh" } }]);
  });

  it("sends the full id of a version picked from the list", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const dialog = await openWith();
    const popover = await picker(dialog);
    fireEvent.click(popover.getByRole("button", { name: "claude-opus-5-5" }));
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
    await waitFor(() => expect(screen.queryByTestId("model-picker-popover")).toBeNull());
    start(dialog);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls[0].body).toEqual({ model: "claude-opus-5-5" });
  });

  it("sends the model alone, as before, with no defaults stored and nothing picked", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const dialog = await openWith(fleet());
    start(dialog);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls[0].body).toEqual({ model: "opus" });
    expect(Object.keys(calls[0].body as object)).toEqual(["model"]);
  });

  it("sends the stored default model and no effort when none was picked on a machine not known to take one, so an older machine still starts it", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const dialog = await openWith(fleet({ defaults: { provider: "claude", model: "sonnet", effort: "low" } }));
    start(dialog);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls[0].body).toEqual({ model: "sonnet" });
    expect(Object.keys(calls[0].body as object)).toEqual(["model"]);
  });
});

describe("the stored effort", () => {
  const stored = { provider: "claude", model: "sonnet", effort: "max" };
  const taking = (start_choices: boolean) => ({ ...fleet({ defaults: stored }), capabilities: { m1: { machine_settings: true, hosts: true, ...(start_choices ? { start_choices } : {}) } } });

  it("starts on the stored effort when the machine is the one serving the page: the trigger reads it, the effort picker holds it and the start sends it", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const dialog = await openWith(fleet({ defaults: stored }), "m1");
    expect(triggerOf(dialog).textContent).toBe("Claude · sonnet · max");
    const popover = await picker(dialog);
    expect(effortOf(popover).value).toBe("max");
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
    await waitFor(() => expect(screen.queryByTestId("model-picker-popover")).toBeNull());
    start(dialog);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls[0].body).toEqual({ model: "sonnet", effort: "max" });
  });

  it("starts on the stored effort on another machine whose daemon takes a chosen effort", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const dialog = await openWith(taking(true), "m0");
    expect(triggerOf(dialog).textContent).toBe("Claude · sonnet · max");
    start(dialog);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls[0].body).toEqual({ model: "sonnet", effort: "max" });
  });

  it("reads auto and sends no effort on a machine whose daemon does not take one, so it still starts", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const dialog = await openWith(taking(false), "m0");
    expect(triggerOf(dialog).textContent).toBe("Claude · sonnet · auto");
    start(dialog);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls[0].body).toEqual({ model: "sonnet" });
  });

  it("offers no effort to pick on a machine whose daemon does not take one, so a change on the Effort picker still starts without one", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const dialog = await openWith(taking(false), "m0");
    const popover = await picker(dialog);
    expect(effortOf(popover).disabled).toBe(true);
    pickEffort(popover, "max");
    expect(triggerOf(dialog).textContent).toBe("Claude · sonnet · auto");
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
    await waitFor(() => expect(screen.queryByTestId("model-picker-popover")).toBeNull());
    start(dialog);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls[0].body).toEqual({ model: "sonnet" });
  });

  it("keeps the Effort picker live on a machine whose daemon takes one", async () => {
    const dialog = await openWith(taking(true), "m0");
    const popover = await picker(dialog);
    expect(effortOf(popover).disabled).toBe(false);
    expect(efforts(popover)).toEqual(["low", "medium", "high", "xhigh", "max"]);
  });

  it("draws the Effort arrow inside the picker's own box, as Settings does", async () => {
    const dialog = await openWith(taking(true), "m0");
    const popover = await picker(dialog);
    const arrow = effortOf(popover).nextElementSibling;
    expect(arrow?.tagName.toLowerCase()).toBe("svg");
    expect((arrow?.getAttribute("class") ?? "").split(" ")).toEqual(expect.arrayContaining(["-ml-6", "mr-2.5", "text-(--set-muted)"]));
    expect((arrow?.getAttribute("class") ?? "").split(" ")).not.toContain("absolute");
    expect((effortOf(popover).parentElement?.getAttribute("class") ?? "").split(" ")).not.toContain("relative");
  });

  it("sends the effort picked over the stored one", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const dialog = await openWith(fleet({ defaults: stored }), "m1");
    const popover = await picker(dialog);
    pickEffort(popover, "low");
    expect(triggerOf(dialog).textContent).toBe("Claude · sonnet · low");
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
    await waitFor(() => expect(screen.queryByTestId("model-picker-popover")).toBeNull());
    start(dialog);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls[0].body).toEqual({ model: "sonnet", effort: "low" });
  });

  it("starts on the default effort Settings shows, high, with none stored, on a machine that takes a chosen effort", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const dialog = await openWith(fleet(), "m1");
    expect(triggerOf(dialog).textContent).toBe("Claude · opus · high");
    start(dialog);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls[0].body).toEqual({ model: "opus", effort: "high" });
  });
});

describe("the account line", () => {
  const openWith = (state = fleet({ defaults })) => openServed(state, "m1");

  it("reads the first enabled identity signed in on the machine, as automatic", async () => {
    const dialog = await openWith();
    const line = within(dialog).getByRole("button", { name: /^Account/ });
    expect(line.textContent).toBe("Accountalex@acme.dev (automatic)Subscription");
  });

  it("skips an identity with no record on the machine when choosing the automatic one", async () => {
    const state = fleet({ defaults });
    state.settings.accounts.providers.claude.order = ["acme/ci@acme.dev", "acme/alex@acme.dev"];
    const dialog = await openWith(state);
    expect(within(dialog).getByRole("button", { name: /^Account/ }).textContent).toBe("Accountalex@acme.dev (automatic)Subscription");
  });

  it("opens a menu headed by the machine, listing only enabled identities signed in on it with their status", async () => {
    const dialog = await openWith();
    const menu = await accountMenu(dialog);
    expect(menu.getByText("Signed in on foundry-w4")).toBeDefined();
    expect(screen.getByRole("menu")).toBeDefined();
    const rows = menu.getAllByRole("menuitemradio");
    expect(rows.map((r) => r.textContent)).toEqual(["alex@acme.devReady", "alex.personal@gmail.comAt limit"]);
    expect(rows[0].getAttribute("aria-checked")).toBe("true");
    expect(rows[1].getAttribute("aria-checked")).toBe("false");
    expect(menu.queryByText("old@example.com")).toBeNull();
    expect(menu.queryByText("ci@acme.dev")).toBeNull();
  });

  it("sends the account picked and no longer says automatic", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const dialog = await openWith();
    const menu = await accountMenu(dialog);
    fireEvent.click(menu.getByRole("menuitemradio", { name: /alex\.personal@gmail\.com/ }));
    await waitFor(() => expect(screen.queryByTestId("account-menu")).toBeNull());
    expect(within(dialog).getByRole("button", { name: /^Account/ }).textContent).toBe("Accountalex.personal@gmail.comSubscription");
    start(dialog);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls[0].body).toEqual({ model: "opus", effort: "high", account: "acme/alex.personal@gmail.com" });
  });

  it("does not send the automatic account", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const dialog = await openWith();
    start(dialog);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls[0].body).not.toHaveProperty("account");
  });

  it.each(["stored", "install"] as const)("reads Gateway, as plain text, and sends no account when the machine's gateway url is %s", async (url) => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const dialog = await openWith(fleet({ defaults, gateway: url }));
    expect(within(dialog).queryByRole("button", { name: /^Account/ })).toBeNull();
    expect(within(dialog).getByText("Account").parentElement?.textContent).toBe("AccountGateway");
    start(dialog);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls[0].body).not.toHaveProperty("account");
  });

  it("reads None signed in on the machine, as plain text, and sends no account when no enabled identity is signed in there", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const state = fleet({ defaults });
    state.accounts = state.accounts.filter((r) => r.owner !== "m1" || r.identity === "acme/old@example.com");
    const dialog = await openWith(state);
    expect(within(dialog).queryByRole("button", { name: /^Account/ })).toBeNull();
    expect(within(dialog).getByText("Account").parentElement?.textContent).toBe("AccountNone signed in on foundry-w4");
    start(dialog);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls[0].body).not.toHaveProperty("account");
  });

  it("reads the automatic account as plain text, offers no menu and sends no account on a machine whose daemon does not take a chosen account", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const state = { ...fleet({ defaults }), capabilities: { m1: { machine_settings: true, hosts: true } } };
    const dialog = await openServed(state, "m0");
    expect(within(dialog).queryByRole("button", { name: /^Account/ })).toBeNull();
    expect(within(dialog).getByText("Account").parentElement?.textContent).toBe("Accountalex@acme.dev (automatic)Subscription");
    start(dialog);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls[0].body).toEqual({ model: "opus" });
  });

  it("is still a menu on another machine whose daemon takes a chosen account", async () => {
    const state = { ...fleet({ defaults }), capabilities: { m1: { machine_settings: true, hosts: true, start_choices: true } } };
    const dialog = await openServed(state, "m0");
    expect(within(dialog).getByRole("button", { name: /^Account/ })).toBeDefined();
  });

  it("is still a choice when the gateway url is none", async () => {
    const dialog = await openWith(fleet({ defaults, gateway: "none" }));
    expect(within(dialog).getByRole("button", { name: /^Account/ })).toBeDefined();
  });
});

describe("a refused start", () => {
  const AT_LIMIT = "alex.personal@gmail.com hit its usage limit on foundry-w4. Try again, or pick another account.";
  const SIGNED_OUT = "alex.personal@gmail.com is signed out on foundry-w4. Sign in again from Settings › AI accounts, or pick another account.";
  const FAILED = "alex.personal@gmail.com could not be checked on foundry-w4; see the daemon log.";
  const NO_ACCOUNT = "No Claude account is signed in on foundry-w4.";
  const refusal = (error: string, reason: string) => json(503, { error, reason });
  const machines = [
    { id: "m1", name: "foundry-w4", listed: true, status: "online" as const, sample: null, workspaces: [] },
    { id: "m2", name: "foundry-w5", listed: true, status: "online" as const, sample: null, workspaces: [] },
  ];

  async function refused(answer: Response, ...more: Response[]) {
    const calls = mockFetch(answer, ...more);
    await renderApp(withFleet(<NewSession workspace="w1" project="acme-web" branch="main" machine={{ id: "m1", name: "foundry-w4" }} />, { state: fleet({ defaults }), here: "m1", machines }));
    fireEvent.click(await screen.findByRole("button", { name: "New session" }));
    const dialog = await screen.findByRole("dialog");
    const menu = await accountMenu(dialog);
    fireEvent.click(menu.getByRole("menuitemradio", { name: /alex\.personal@gmail\.com/ }));
    await waitFor(() => expect(screen.queryByTestId("account-menu")).toBeNull());
    start(dialog);
    await within(dialog).findByRole("alert");
    return { dialog, calls };
  }

  const actions = (notice: HTMLElement) => within(notice).getAllByRole("button").map((b) => b.textContent);

  it("shows the at-limit sentence as sent, in the amber notice, with Try again and Pick another account", async () => {
    const { dialog } = await refused(refusal(AT_LIMIT, "account_at_limit"));
    const notice = within(dialog).getByTestId("usage-limit-notice");
    expect(within(notice).getByRole("alert").textContent).toBe(AT_LIMIT);
    expect(notice.className).toContain("outline-(--set-warn)");
    expect(actions(notice)).toEqual(["Try again", "Pick another account"]);
    expect(within(notice).getByRole("button", { name: "Try again" }).className).toContain("text-(--set-warn)");
    expect(within(notice).getByRole("button", { name: "Pick another account" }).className).toContain("text-(--set-muted)");
    expect(screen.getByRole("dialog")).toBe(dialog);
  });

  it("shows the sentence the daemon sent, not one rebuilt in the web", async () => {
    const { dialog } = await refused(refusal("someone hit a limit somewhere.", "account_at_limit"));
    expect(within(within(dialog).getByTestId("usage-limit-notice")).getByRole("alert").textContent).toBe("someone hit a limit somewhere.");
  });

  it("resends the same start with try_again when Try again is pressed, and closes once it starts", async () => {
    const { dialog, calls } = await refused(refusal(AT_LIMIT, "account_at_limit"), json(201, { id: "s2" }));
    fireEvent.click(within(dialog).getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls.map((c) => c.body)).toEqual([
      { model: "opus", effort: "high", account: "acme/alex.personal@gmail.com" },
      { model: "opus", effort: "high", account: "acme/alex.personal@gmail.com", try_again: true },
    ]);
  });

  it("does not send try_again on a plain start after a refusal", async () => {
    const { dialog, calls } = await refused(refusal(AT_LIMIT, "account_at_limit"), json(201, { id: "s2" }));
    start(dialog);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls[1].body).not.toHaveProperty("try_again");
  });

  it("opens the Account menu when Pick another account is pressed, and clears the notice once another is picked", async () => {
    const { dialog } = await refused(refusal(AT_LIMIT, "account_at_limit"));
    fireEvent.click(within(dialog).getByRole("button", { name: "Pick another account" }));
    const menu = within(await screen.findByTestId("account-menu"));
    fireEvent.click(menu.getByRole("menuitemradio", { name: /alex@acme\.dev/ }));
    await waitFor(() => expect(screen.queryByTestId("account-menu")).toBeNull());
    expect(within(dialog).getByRole("button", { name: /^Account/ }).textContent).toBe("Accountalex@acme.devSubscription");
    expect(within(dialog).queryByTestId("usage-limit-notice")).toBeNull();
  });

  it("shows the signed-out sentence in the red notice, with Sign in again and Pick another account", async () => {
    const { dialog } = await refused(refusal(SIGNED_OUT, "account_signed_out"));
    const notice = within(dialog).getByTestId("signed-out-notice");
    expect(within(notice).getByRole("alert").textContent).toBe(SIGNED_OUT);
    expect(notice.className).toContain("outline-(--set-err)");
    expect(actions(notice)).toEqual(["Sign in again", "Pick another account"]);
    expect(within(notice).getByRole("button", { name: "Sign in again" }).className).toContain("text-(--set-err)");
  });

  it("opens Add Claude account with the refusing machine selected when Sign in again is pressed", async () => {
    const { dialog } = await refused(refusal(SIGNED_OUT, "account_signed_out"));
    fireEvent.click(within(dialog).getByRole("button", { name: "Sign in again" }));
    const modal = within(await screen.findByTestId("add-claude-account-modal"));
    expect(modal.getByRole("radio", { name: "foundry-w4" }).getAttribute("aria-checked")).toBe("true");
    expect(modal.getByRole("radio", { name: "foundry-w5" }).getAttribute("aria-checked")).toBe("false");
    expect(modal.getByRole("heading").textContent).toBe("Sign in as alex.personal@gmail.com");
  });

  it.each([
    ["Escape", () => fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" })],
    ["its Close button", () => fireEvent.click(within(screen.getByTestId("add-claude-account-modal")).getByRole("button", { name: "Close" }))],
  ])("leaves New Session as it was when Add Claude account is closed with %s", async (_, close) => {
    const { dialog } = await refused(refusal(SIGNED_OUT, "account_signed_out"));
    fireEvent.change(within(dialog).getByLabelText("Prompt"), { target: { value: "Keep this prompt" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Sign in again" }));
    await screen.findByTestId("add-claude-account-modal");
    close();
    await waitFor(() => expect(screen.queryByTestId("add-claude-account-modal")).toBeNull());
    expect(screen.getByTestId("new-session-dialog")).toBe(dialog);
    expect((within(dialog).getByLabelText("Prompt") as HTMLTextAreaElement).value).toBe("Keep this prompt");
    expect(within(within(dialog).getByTestId("signed-out-notice")).getByRole("alert").textContent).toBe(SIGNED_OUT);
  });

  it("keeps the generic title on Sign in again when the start chose its account itself", async () => {
    mockFetch(refusal(SIGNED_OUT, "account_signed_out"));
    await renderApp(withFleet(<NewSession workspace="w1" project="acme-web" branch="main" machine={{ id: "m1", name: "foundry-w4" }} />, { state: fleet({ defaults }), here: "m1", machines }));
    fireEvent.click(await screen.findByRole("button", { name: "New session" }));
    const dialog = await screen.findByRole("dialog");
    start(dialog);
    await within(dialog).findByRole("alert");
    fireEvent.click(within(dialog).getByRole("button", { name: "Sign in again" }));
    expect(within(await screen.findByTestId("add-claude-account-modal")).getByRole("heading").textContent).toBe("Add Claude account");
  });

  it("drops the signed-out notice once Sign in again signs an account in", async () => {
    FakeSocket.install();
    vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
    const { dialog } = await refused(refusal(SIGNED_OUT, "account_signed_out"), json(200, { sign_in: "s1", terminal: "t1" }), json(200, { state: "signed_in", email: "alex.personal@gmail.com", plan: { subscription: "max" } }));
    fireEvent.click(within(dialog).getByRole("button", { name: "Sign in again" }));
    fireEvent.click(within(await screen.findByTestId("add-claude-account-modal")).getByRole("button", { name: "Open sign-in terminal" }));
    const result = await screen.findByTestId("signed-in-modal", {}, { timeout: 4000 });
    fireEvent.click(within(result).getByRole("button", { name: "Done" }));
    await waitFor(() => expect(screen.queryByTestId("signed-in-modal")).toBeNull());
    expect(within(dialog).queryByTestId("signed-out-notice")).toBeNull();
    expect(screen.getByTestId("new-session-dialog")).toBe(dialog);
  });

  it("keeps the notice when Try again is refused again, and still sends try_again on the next Try again", async () => {
    const { dialog, calls } = await refused(refusal(AT_LIMIT, "account_at_limit"), refusal(AT_LIMIT, "account_at_limit"), json(201, { id: "s2" }));
    fireEvent.click(within(dialog).getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(calls).toHaveLength(2));
    const notice = await within(dialog).findByTestId("usage-limit-notice");
    expect(within(notice).getByRole("alert").textContent).toBe(AT_LIMIT);
    fireEvent.click(within(notice).getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls.map((c) => c.body)).toEqual([
      { model: "opus", effort: "high", account: "acme/alex.personal@gmail.com" },
      { model: "opus", effort: "high", account: "acme/alex.personal@gmail.com", try_again: true },
      { model: "opus", effort: "high", account: "acme/alex.personal@gmail.com", try_again: true },
    ]);
  });

  it("opens with no notice and no Account menu after closing a refused dialog with the menu open", async () => {
    const { dialog } = await refused(refusal(AT_LIMIT, "account_at_limit"));
    fireEvent.click(within(dialog).getByRole("button", { name: "Pick another account" }));
    await screen.findByTestId("account-menu");
    fireEvent.click(within(dialog).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    fireEvent.click(screen.getByRole("button", { name: "New session" }));
    const again = await screen.findByTestId("new-session-dialog");
    expect(within(again).queryByTestId("usage-limit-notice")).toBeNull();
    expect(screen.queryByTestId("account-menu")).toBeNull();
    expect(screen.queryByTestId("add-claude-account-modal")).toBeNull();
  });

  it("does not send try_again from Try again where the machine takes no start choices", async () => {
    const calls = mockFetch(refusal(AT_LIMIT, "account_at_limit"), json(201, { id: "s2" }));
    const state = { ...fleet({ defaults }), capabilities: { m1: { machine_settings: true, hosts: true } } };
    const dialog = await openServed(state, "m0");
    start(dialog);
    const notice = await within(dialog).findByTestId("usage-limit-notice");
    fireEvent.click(within(notice).getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[1].body).not.toHaveProperty("try_again");
    expect(calls[1].body).toEqual(calls[0].body);
  });

  it("opens the Account menu from the signed-out notice's Pick another account", async () => {
    const { dialog } = await refused(refusal(SIGNED_OUT, "account_signed_out"));
    fireEvent.click(within(dialog).getByRole("button", { name: "Pick another account" }));
    expect(await screen.findByTestId("account-menu")).toBeDefined();
  });

  it.each([
    ["account_failed", FAILED],
    ["no_account", NO_ACCOUNT],
  ])("shows the %s sentence as sent with only Pick another account", async (reason, sentence) => {
    const { dialog } = await refused(refusal(sentence, reason));
    const notice = within(dialog).getByTestId("account-refused-notice");
    expect(within(notice).getByRole("alert").textContent).toBe(sentence);
    expect(actions(notice)).toEqual(["Pick another account"]);
    fireEvent.click(within(notice).getByRole("button", { name: "Pick another account" }));
    expect(await screen.findByTestId("account-menu")).toBeDefined();
  });

  it("keeps the plain could-not line for a refusal that is not about the account", async () => {
    const { dialog } = await refused(json(500, { error: "spawn failed" }));
    expect(within(dialog).queryByRole("button", { name: "Pick another account" })).toBeNull();
    expect(within(dialog).getByRole("alert").textContent).toContain("spawn failed");
  });

  it("offers Pick another account disabled where the account is not a menu", async () => {
    const calls = mockFetch(refusal(NO_ACCOUNT, "no_account"));
    const state = { ...fleet({ defaults }), capabilities: { m1: { machine_settings: true, hosts: true } } };
    const dialog = await openServed(state, "m0");
    start(dialog);
    const notice = await within(dialog).findByTestId("account-refused-notice");
    expect((within(notice).getByRole("button", { name: "Pick another account" }) as HTMLButtonElement).disabled).toBe(true);
    expect(calls).toHaveLength(1);
  });
});

describe("a stored effort outside the list", () => {
  const legacy = { provider: "claude", model: "sonnet", effort: "hihg" };

  it("starts on high, the effort with none stored, so the daemon does not refuse the start", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const dialog = await openWith(fleet({ defaults: legacy }), "m1");
    expect(triggerOf(dialog).textContent).toBe("Claude · sonnet · high");
    const popover = await picker(dialog);
    expect(effortOf(popover).value).toBe("high");
    expect(efforts(popover)).toEqual(["low", "medium", "high", "xhigh", "max"]);
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
    await waitFor(() => expect(screen.queryByTestId("model-picker-popover")).toBeNull());
    start(dialog);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls[0].body).toEqual({ model: "sonnet", effort: "high" });
  });
});
