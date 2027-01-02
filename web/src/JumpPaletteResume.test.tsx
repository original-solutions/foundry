import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { searchIssues, type AnyRecord } from "./api";
import { fleet } from "./fleet";
import { JumpPalette } from "./JumpPalette";
import { useResume } from "./resume";
import { TerminalActions, useTerminalActions } from "./TerminalMenu";
import { ME, sample, session, settings, terminal, workspace } from "./test-fixtures";
import { fakeDaemon, json, renderApp, withFleet } from "./test-utils";

vi.mock("./api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./api")>()),
  searchIssues: vi.fn(),
}));

const DAY = 24 * 60 * 60 * 1000;

const records = (): AnyRecord[] => {
  const r = session(ME, "s5", "w1", "t5", "failed", { since: Date.now() - 2 * DAY, name: "auth spike" });
  return [
    sample(ME, 1),
    workspace(ME, "w1", "fix login"),
    terminal(ME, "t1", "w1", "running"),
    session(ME, "s1", "w1", "t1", "working", { model: "sonnet" }),
    terminal(ME, "t5", "w1", "exited", { deleted: true }),
    { ...r, body: { ...r.body, conversation: "c-s5" } } as AnyRecord,
  ];
};

const ended = fleet(records(), settings(), {}, [ME], undefined, { now: Date.now() });

const listed = (dialog: HTMLElement) => within(within(dialog).getByRole("listbox"));

const said = (dialog: HTMLElement, text: string) => within(dialog).getByText(text).getAttribute("role");

beforeEach(() => {
  vi.mocked(searchIssues).mockResolvedValue({ items: [], skipped: [] });
});

function held() {
  let answer: (r: Response) => void = () => undefined;
  const reply = new Promise<Response>((resolve) => {
    answer = resolve;
  });
  return { reply, answer };
}

function OnItsPage() {
  const { start, pending } = useResume("s5", false);
  const at = useTerminalActions();
  return (
    <>
      <button type="button" onClick={start}>
        {pending ? "Its page is resuming" : "Resume on its page"}
      </button>
      <button type="button" onClick={() => void at?.resume("s5", "auth spike")}>
        Resume from the palette
      </button>
    </>
  );
}

async function palette() {
  const onOpen = vi.fn();
  function Shown() {
    const [open, setOpen] = useState(true);
    return (
      <TerminalActions onOpen={onOpen} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
        <button type="button" onClick={() => setOpen(true)}>
          Open the palette
        </button>
        <OnItsPage />
        <JumpPalette machines={ended} open={open} onOpenChange={setOpen} onCreate={vi.fn()} />
      </TerminalActions>
    );
  }
  await renderApp(withFleet(<Shown />, { machines: ended }));
  const dialog = await screen.findByRole("dialog", { name: "Jump to" });
  const input = within(dialog).getByRole("combobox");
  fireEvent.change(input, { target: { value: "auth" } });
  return { dialog, input, onOpen };
}

describe("resuming from the palette", () => {
  it("stays open on the ended session, which reads Resuming…, until its new terminal opens", async () => {
    const unsettle = held();
    const { reads } = fakeDaemon({ "/api/machine": () => json(200, { id: ME }), "POST /api/sessions/:id/unsettle": () => unsettle.reply });
    const { dialog, input, onOpen } = await palette();
    fireEvent.keyDown(input, { key: "Tab" });
    fireEvent.keyDown(input, { key: "Enter" });

    const row = await waitFor(() => listed(dialog).getByRole("option", { name: /auth spike/, selected: true }));
    expect(input.getAttribute("value")).toBe("auth");
    expect(row.textContent).toContain("Resuming…");
    expect(said(dialog, "Resuming auth spike…")).toBe("status");

    fireEvent.keyDown(input, { key: "Enter" });
    fireEvent.keyDown(input, { key: "Tab" });
    expect(within(dialog).queryByRole("option", { name: "Resume" })).toBeNull();
    expect(reads.filter((r) => r.method === "POST")).toHaveLength(1);
    expect(screen.getByRole("dialog", { name: "Jump to" })).toBe(dialog);

    unsettle.answer(json(200, { terminal: "t9" }));
    await waitFor(() => expect(onOpen).toHaveBeenCalledWith("t9"));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull());
  });

  it("still reads Resuming… and offers no second Resume when the palette is closed and opened again", async () => {
    const unsettle = held();
    const { reads } = fakeDaemon({ "/api/machine": () => json(200, { id: ME }), "POST /api/sessions/:id/unsettle": () => unsettle.reply });
    const { input, onOpen } = await palette();
    fireEvent.keyDown(input, { key: "Tab" });
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => expect(said(screen.getByRole("dialog"), "Resuming auth spike…")).toBe("status"));
    fireEvent.keyDown(input, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull());

    fireEvent.click(screen.getByRole("button", { name: "Open the palette" }));
    const again = await screen.findByRole("dialog", { name: "Jump to" });
    const box = within(again).getByRole("combobox");
    fireEvent.change(box, { target: { value: "auth" } });
    expect(listed(again).getByRole("option", { name: /auth spike/ }).textContent).toContain("Resuming…");
    expect(said(again, "Resuming auth spike…")).toBe("status");
    fireEvent.keyDown(box, { key: "Tab" });
    expect(listed(again).getAllByRole("option")[0].textContent).toBe("Open its page");
    expect(reads.filter((r) => r.method === "POST")).toHaveLength(1);

    unsettle.answer(json(200, { terminal: "t9" }));
    await waitFor(() => expect(onOpen).toHaveBeenCalledWith("t9"));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull());
  });

  it("closes a palette opened again meanwhile when the Resume is refused, so the reason shows", async () => {
    const unsettle = held();
    fakeDaemon({ "/api/machine": () => json(200, { id: ME }), "POST /api/sessions/:id/unsettle": () => unsettle.reply });
    const { input } = await palette();
    fireEvent.keyDown(input, { key: "Tab" });
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => expect(said(screen.getByRole("dialog"), "Resuming auth spike…")).toBe("status"));
    fireEvent.keyDown(input, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull());

    fireEvent.click(screen.getByRole("button", { name: "Open the palette" }));
    const again = await screen.findByRole("dialog", { name: "Jump to" });
    fireEvent.change(within(again).getByRole("combobox"), { target: { value: "fix" } });

    unsettle.answer(json(409, { error: "its branch is gone" }));
    expect((await screen.findByRole("alert")).textContent).toContain("Could not resume auth spike: its branch is gone.");
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull());
  });

  it("closes on a refusal so the reason shows, and offers Resume again", async () => {
    fakeDaemon({ "/api/machine": () => json(200, { id: ME }), "POST /api/sessions/:id/unsettle": () => json(409, { error: "its branch is gone" }) });
    const { input } = await palette();
    fireEvent.keyDown(input, { key: "Tab" });
    fireEvent.keyDown(input, { key: "Enter" });

    expect((await screen.findByRole("alert")).textContent).toContain("Could not resume auth spike: its branch is gone.");
    expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Open the palette" }));
    const again = await screen.findByRole("dialog", { name: "Jump to" });
    const box = within(again).getByRole("combobox");
    fireEvent.change(box, { target: { value: "auth" } });
    expect(listed(again).getByRole("option", { name: /auth spike/ }).textContent).not.toContain("Resuming…");
    fireEvent.keyDown(box, { key: "Tab" });
    expect(listed(again).getAllByRole("option")[0].textContent).toBe("Resume");
  });

  it("reads Resuming… and sends nothing for a session its own page is already resuming", async () => {
    const unsettle = held();
    const { reads } = fakeDaemon({ "/api/machine": () => json(200, { id: ME }), "POST /api/sessions/:id/unsettle": () => unsettle.reply });
    const { dialog, input, onOpen } = await palette();
    fireEvent.click(screen.getByText("Resume on its page"));
    await waitFor(() => expect(said(dialog, "Resuming auth spike…")).toBe("status"));
    expect(listed(dialog).getByRole("option", { name: /auth spike/ }).textContent).toContain("Resuming…");
    fireEvent.keyDown(input, { key: "Tab" });
    expect(listed(dialog).getAllByRole("option")[0].textContent).toBe("Open its page");

    fireEvent.click(screen.getByText("Resume from the palette"));
    unsettle.answer(json(200, { terminal: "t9" }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull());
    expect(reads.filter((r) => r.method === "POST")).toHaveLength(1);
    expect(onOpen).not.toHaveBeenCalled();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("marks the New shell row it is starting and names its workspace at the foot", async () => {
    const started = held();
    fakeDaemon({ "/api/machine": () => json(200, { id: ME }), "POST /api/workspaces/:id/shells": () => started.reply });
    const { dialog, input } = await palette();
    fireEvent.change(input, { target: { value: "new shell fix" } });
    fireEvent.keyDown(input, { key: "Enter" });

    const row = await waitFor(() => listed(dialog).getByRole("option", { name: /New shell in fix login/ }));
    await waitFor(() => expect(row.textContent).toContain("Starting…"));
    expect(said(dialog, "Starting a shell in fix login…")).toBe("status");
    started.answer(json(201, { id: "t7" }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull());
  });
});
