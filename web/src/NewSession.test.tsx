import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { NewSession } from "./NewSession";
import { json, mockFetch, renderApp } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

describe("NewSession", () => {
  it("opens with the keyboard in the first prompt, not on the model, and Start as the form's one action", async () => {
    await renderApp(<NewSession workspace="w1" name="fix login" />);

    fireEvent.click(await screen.findByRole("button", { name: "New session" }));
    const dialog = await screen.findByRole("dialog");
    await waitFor(() => expect(document.activeElement).toBe(within(dialog).getByLabelText("First prompt")));
    expect(within(dialog).getByRole("button", { name: "Start" }).className).toContain("bg-emerald-400");
  });

  it("starts a session in the workspace with the model given, then closes", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    await renderApp(<NewSession workspace="w1" name="fix login" />);

    fireEvent.click(await screen.findByRole("button", { name: "New session" }));
    const dialog = await screen.findByRole("dialog");
    expect((within(dialog).getByLabelText("Model") as HTMLInputElement).value).toBe("opus");
    fireEvent.change(within(dialog).getByLabelText("Model"), { target: { value: "sonnet" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls).toEqual([{ url: "/api/workspaces/w1/sessions", method: "POST", body: { model: "sonnet" } }]);
  });

  it("starts the session on the first prompt written, Ctrl+Enter in it starting", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    await renderApp(<NewSession workspace="w1" name="fix login" />);

    fireEvent.click(await screen.findByRole("button", { name: "New session" }));
    const dialog = await screen.findByRole("dialog");
    const prompt = within(dialog).getByLabelText("First prompt");
    fireEvent.change(prompt, { target: { value: "Find why login redirects twice" } });
    fireEvent.keyDown(prompt, { key: "Enter", ctrlKey: true });

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls).toEqual([{ url: "/api/workspaces/w1/sessions", method: "POST", body: { model: "opus", prompt: "Find why login redirects twice" } }]);
  });

  it("keeps the dialog open with the daemon's words when the session is refused", async () => {
    mockFetch(json(500, { error: "set FOUNDRY_GATEWAY_URL" }));
    await renderApp(<NewSession workspace="w1" name="fix login" />);

    fireEvent.click(await screen.findByRole("button", { name: "New session" }));
    const dialog = await screen.findByRole("dialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));

    expect((await within(dialog).findByRole("alert")).textContent).toBe("Could not start a session in fix login: set FOUNDRY_GATEWAY_URL.");
    expect(screen.getByRole("dialog")).toBeDefined();
  });

  it("is a fresh dialog when reopened after a refusal", async () => {
    mockFetch(json(500, { error: "set FOUNDRY_GATEWAY_URL" }));
    await renderApp(<NewSession workspace="w1" name="fix login" />);

    fireEvent.click(await screen.findByRole("button", { name: "New session" }));
    fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Start" }));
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
    await renderApp(<NewSession workspace="w1" name="fix login" />);

    fireEvent.click(await screen.findByRole("button", { name: "New session" }));
    fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Start" }));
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

  it("sends a picked file before the session and starts it on the prompt and the file's path", async () => {
    const calls = mockFetch(sent("shot.txt"), json(201, { id: "s2" }));
    await renderApp(<NewSession workspace="w1" name="fix login" />);
    const dialog = await open();
    const file = named("shot.txt");
    pick(dialog, file);
    expect((within(dialog).getByLabelText("Attach files") as HTMLInputElement).value).toBe("");
    expect(within(dialog).getByRole("list", { name: "Attached files" })).toBeDefined();
    fireEvent.change(within(dialog).getByLabelText("First prompt"), { target: { value: "Why is this broken?" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls).toEqual([
      { url: "/api/workspaces/w1/files?name=shot.txt", method: "POST", body: file },
      { url: "/api/workspaces/w1/sessions", method: "POST", body: { model: "opus", prompt: "Why is this broken?\n\n/kept/shot.txt" } },
    ]);
  });

  it("adds a pasted file as a chip and puts no text in the box, and pastes text as before when no file is on the clipboard", async () => {
    mockFetch();
    await renderApp(<NewSession workspace="w1" name="fix login" />);
    const dialog = await open();
    const box = within(dialog).getByLabelText("First prompt") as HTMLTextAreaElement;

    expect(paste(box, [named("log.txt")])).toBe(false);
    expect(chips(dialog)).toHaveLength(1);
    expect(chips(dialog)[0]).toContain("log.txt");
    expect(box.value).toBe("");
    expect(paste(box, [], "some words")).toBe(true);
    expect(chips(dialog)).toHaveLength(1);
  });

  it("starts on the paths alone, in order, when no prompt is written", async () => {
    const calls = mockFetch(sent("a.txt"), sent("b.txt"), json(201, { id: "s2" }));
    await renderApp(<NewSession workspace="w1" name="fix login" />);
    const dialog = await open();
    pick(dialog, named("a.txt"), named("b.txt"));
    const start = within(dialog).getByRole("button", { name: "Start" }) as HTMLButtonElement;
    expect(start.disabled).toBe(false);
    fireEvent.click(start);

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls.map((call) => call.url)).toEqual(["/api/workspaces/w1/files?name=a.txt", "/api/workspaces/w1/files?name=b.txt", "/api/workspaces/w1/sessions"]);
    expect(calls[2].body).toEqual({ model: "opus", prompt: "/kept/a.txt /kept/b.txt" });
  });

  it("starts no session when a file cannot be sent, keeps the prompt and files, and sends every file again on the next Start", async () => {
    const calls = mockFetch(sent("a.txt"), json(413, { error: "file is over the 4 MB carry limit." }));
    await renderApp(<NewSession workspace="w1" name="fix login" />);
    const dialog = await open();
    pick(dialog, named("a.txt"), named("b.txt"));
    fireEvent.change(within(dialog).getByLabelText("First prompt"), { target: { value: "Look" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));

    expect((await within(dialog).findByRole("alert")).textContent).toBe("b.txt could not be sent: file is over the 4 MB carry limit. The session did not start.");
    expect(calls.map((call) => call.url)).toEqual(["/api/workspaces/w1/files?name=a.txt", "/api/workspaces/w1/files?name=b.txt"]);
    expect((within(dialog).getByLabelText("First prompt") as HTMLTextAreaElement).value).toBe("Look");
    expect(chips(dialog)).toHaveLength(2);

    const again = mockFetch(sent("a.txt"), sent("b.txt"), json(201, { id: "s2" }));
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(again.map((call) => call.url)).toEqual(["/api/workspaces/w1/files?name=a.txt", "/api/workspaces/w1/files?name=b.txt", "/api/workspaces/w1/sessions"]);
    expect(again[2].body).toEqual({ model: "opus", prompt: "Look\n\n/kept/a.txt /kept/b.txt" });
  });

  it("keeps the prompt and files and says the daemon's words when the session is refused after the files were sent", async () => {
    mockFetch(sent("a.txt"), json(500, { error: "set FOUNDRY_GATEWAY_URL" }));
    await renderApp(<NewSession workspace="w1" name="fix login" />);
    const dialog = await open();
    pick(dialog, named("a.txt"));
    fireEvent.change(within(dialog).getByLabelText("First prompt"), { target: { value: "Look" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));

    expect((await within(dialog).findByRole("alert")).textContent).toBe("Could not start a session in fix login: set FOUNDRY_GATEWAY_URL.");
    expect((within(dialog).getByLabelText("First prompt") as HTMLTextAreaElement).value).toBe("Look");
    expect(chips(dialog)).toHaveLength(1);
    expect(chips(dialog)[0]).toContain("a.txt");
  });

  it("sends only the files whose chips are left", async () => {
    const calls = mockFetch(sent("b.txt"), json(201, { id: "s2" }));
    await renderApp(<NewSession workspace="w1" name="fix login" />);
    const dialog = await open();
    pick(dialog, named("a.txt"), named("b.txt"));
    fireEvent.click(within(dialog).getByRole("button", { name: "Remove a.txt" }));
    expect(chips(dialog)).toHaveLength(1);
    expect(chips(dialog)[0]).toContain("b.txt");
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls.map((call) => call.url)).toEqual(["/api/workspaces/w1/files?name=b.txt", "/api/workspaces/w1/sessions"]);
    expect(calls[1].body).toEqual({ model: "opus", prompt: "/kept/b.txt" });
  });

  it("refuses a file over the limit and an eleventh file, saying why, and keeps the rest", async () => {
    mockFetch();
    await renderApp(<NewSession workspace="w1" name="fix login" />);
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
    await renderApp(<NewSession workspace="w1" name="fix login" />);
    const dialog = await open();
    pick(dialog, named("a.txt"));
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));

    await waitFor(() => expect((within(dialog).getByLabelText("Attach files") as HTMLInputElement).disabled).toBe(true));
    expect((within(dialog).getByRole("button", { name: "Remove a.txt" }) as HTMLButtonElement).disabled).toBe(true);
    expect(paste(within(dialog).getByLabelText("First prompt"), [named("late.txt")])).toBe(true);
    expect(chips(dialog)).toHaveLength(1);
    answer(json(201, { path: "/kept/a.txt" }));
  });

  it("starts no session when cancelled while a file is being sent", async () => {
    let answer: (response: Response) => void = () => {};
    const fetched = vi.fn<(url: string, init?: RequestInit) => Promise<Response>>((url) => (url.endsWith("/sessions") ? Promise.resolve(json(201, { id: "s2" })) : new Promise<Response>((resolve) => (answer = resolve))));
    vi.stubGlobal("fetch", fetched);
    const started = vi.fn();
    await renderApp(<NewSession workspace="w1" name="fix login" onStarted={started} />);
    const dialog = await open();
    pick(dialog, named("a.txt"), named("b.txt"));
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));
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
    await renderApp(<NewSession workspace="w1" name="fix login" />);
    const dialog = await open();
    pick(dialog, named("a.txt"));
    const prompt = within(dialog).getByRole("textbox", { name: "First prompt" });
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
    await renderApp(<NewSession workspace="w1" name="fix login" />);
    const dialog = await open();
    pick(dialog, named("a.txt"), sized("video.mov", 25 * MB + 1));
    expect(within(dialog).getByRole("alert")).toBeDefined();
    fireEvent.change(within(dialog).getByLabelText("First prompt"), { target: { value: "Look" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    const again = await open();
    expect(within(again).queryByRole("list", { name: "Attached files" })).toBeNull();
    expect((within(again).getByLabelText("First prompt") as HTMLTextAreaElement).value).toBe("");
    expect(within(again).queryByRole("alert")).toBeNull();
  });
});
