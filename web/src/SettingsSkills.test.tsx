import { cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Skill } from "./api";
import { emptyState } from "./fleet";
import { forgetAdding, SettingsSkills } from "./SettingsSkills";
import { put } from "./skillHandles";
import { settings } from "./test-fixtures";
import { json, pageProps, renderApp } from "./test-utils";

vi.mock("./skillHandles", () => ({ get: vi.fn(async () => undefined), put: vi.fn(async () => {}) }));

const UNREADABLE = "unreadable-file";
const NO_FILE = "file-that-cannot-be-opened";
const CHANGED = "file-changed-since-the-review";

type Tree = { [name: string]: string | number | Tree };

function file(name: string, content: string | number) {
  const bytes = typeof content === "string" ? new TextEncoder().encode(content) : new Uint8Array(content);
  return {
    kind: "file" as const,
    name,
    getFile: async () => {
      if (content === NO_FILE) throw new DOMException(`${name} could not be opened`, "NotFoundError");
      return {
        size: bytes.length,
        text: async () => (content === UNREADABLE ? Promise.reject(new Error("unreadable")) : new TextDecoder().decode(bytes)),
        arrayBuffer: async () => {
          if (content === CHANGED) throw new DOMException(`${name} changed since it was read`, "NotReadableError");
          return bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
        },
      };
    },
  };
}

function dir(name: string, tree: Tree): FileSystemDirectoryHandle {
  const entries = Object.entries(tree).map(([child, value]) => (typeof value === "object" ? dir(child, value) : file(child, value)));
  return {
    kind: "directory",
    name,
    values: async function* () {
      for (const entry of entries) yield entry;
    },
  } as unknown as FileSystemDirectoryHandle;
}

const skillText = (name: string, quote = "") => `---\nname: ${quote}${name}${quote}\ndescription: Does ${name}\n---\nBody\n`;

const NOTE = "Adding skills needs Chrome or Edge, with Foundry open at localhost or over HTTPS.";

let shown = vi.fn(async (...args: unknown[]) => args[0]);

function picker(root: FileSystemDirectoryHandle | DOMException | Promise<FileSystemDirectoryHandle>) {
  const show = vi.fn(async (...args: unknown[]) => {
    void args;
    if (root instanceof DOMException) throw root;
    return root;
  });
  shown = show;
  vi.stubGlobal("showDirectoryPicker", show);
  return show;
}

afterEach(() => {
  cleanup();
  forgetAdding();
  vi.unstubAllGlobals();
  vi.mocked(put).mockClear();
});

const skill = (id: string, name: string, extra: Partial<Skill> = {}): Skill => ({ id, name, description: `First line of ${name}\nsecond line`, digest: "0".repeat(64), size: 2048, files: 3, ...extra });

async function open(skills: Skill[] = [], stamps: Record<string, { seq: number; by: string }> = {}, root?: FileSystemDirectoryHandle) {
  if (root) picker(root);
  const state = { ...emptyState, synced: true, settings: settings({ skills: Object.fromEntries(skills.map((s) => [s.id, s])), stamps }) };
  return renderApp(<SettingsSkills {...pageProps({ state })} />);
}

const addButton = () => screen.getByRole("button", { name: "Add skills" }) as HTMLButtonElement;

async function add() {
  const show = shown;
  fireEvent.click(addButton());
  await waitFor(() => expect(show).toHaveBeenCalled());
  return show;
}

describe("SettingsSkills add", () => {
  it("disables Add skills with the note where showDirectoryPicker is missing", async () => {
    await open();
    expect(addButton().disabled).toBe(true);
    expect(screen.getByText(NOTE)).toBeDefined();
  });

  it("enables Add skills, with no note, where showDirectoryPicker exists", async () => {
    picker(dir("x", {}));
    await open();
    expect(addButton().disabled).toBe(false);
    expect(screen.queryByText(NOTE)).toBeNull();
  });

  it("asks the picker for read access only", async () => {
    await open([], {}, dir("review", { "SKILL.md": skillText("review") }));
    const show = await add();
    expect(show).toHaveBeenCalledWith({ mode: "read" });
  });

  it("does nothing when the picker is cancelled", async () => {
    const show = picker(new DOMException("cancelled", "AbortError"));
    await open();
    fireEvent.click(addButton());
    await waitFor(() => expect(show).toHaveBeenCalled());
    await waitFor(() => expect(addButton().disabled).toBe(false));
    expect(screen.queryByRole("list", { name: "Review" })).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("shows the error of a picker that fails for another reason", async () => {
    const show = picker(new DOMException("x", "SecurityError"));
    await open();
    fireEvent.click(addButton());
    await waitFor(() => expect(show).toHaveBeenCalled());
    expect((await screen.findByRole("alert")).textContent).toBe("x");
  });

  it("disables Add skills while a pick is being read", async () => {
    let release!: (root: FileSystemDirectoryHandle) => void;
    const held = new Promise<FileSystemDirectoryHandle>((resolve) => (release = resolve));
    picker(held);
    await open();
    fireEvent.click(addButton());
    await waitFor(() => expect(addButton().disabled).toBe(true));
    release(dir("review", { "SKILL.md": skillText("review") }));
    await screen.findByRole("list", { name: "Review" });
  });

  it("marks the second of two folders that preview one name replaces, with a note, and imports both", async () => {
    const calls = uploads(json(201, { id: "k1", name: "same", replaced: false }), json(201, { id: "k2", name: "same", replaced: true }));
    await open([], {}, dir("lib", { one: { "SKILL.md": skillText("same") }, two: { "SKILL.md": skillText("same") } }));
    await add();
    const second = await screen.findByRole("listitem", { name: "two" });
    expect(second.textContent).toContain("replaces");
    expect(second.textContent).toContain('same name as "one", earlier in this pick');
    const first = screen.getByRole("listitem", { name: "one" });
    expect(first.textContent).toContain("new");
    expect(first.textContent).not.toContain("earlier in this pick");
    fireEvent.click(screen.getByRole("button", { name: /^Import/ }));
    await waitFor(() => expect(calls).toHaveLength(2));
  });

  it("shows a skill folder as one row", async () => {
    await open([], {}, dir("review", { "SKILL.md": skillText("review"), "a.md": "xx" }));
    await add();
    const rows = await within(await screen.findByRole("list", { name: "Review" })).findAllByRole("listitem");
    expect(rows).toHaveLength(1);
    expect(rows[0]!.textContent).toContain("review");
    expect(rows[0]!.textContent).toContain("new");
  });

  it("shows each skill folder of a library as a row, in folder order", async () => {
    await open([], {}, dir("lib", { alpha: { "SKILL.md": skillText("alpha") }, beta: { "SKILL.md": skillText("beta") }, notes: { "x.md": "x" } }));
    await add();
    const rows = await within(await screen.findByRole("list", { name: "Review" })).findAllByRole("listitem");
    expect(rows.map((r) => r.getAttribute("aria-label"))).toEqual(["alpha", "beta"]);
  });

  it("shows the error and no review when a file of the pick cannot be opened", async () => {
    const calls = uploads();
    await open([], {}, dir("lib", { alpha: { "SKILL.md": skillText("alpha") }, beta: { "SKILL.md": skillText("beta"), scripts: { "run.sh": NO_FILE } } }));
    await add();
    expect((await screen.findByRole("alert")).textContent).toBe("run.sh could not be opened");
    expect(screen.queryByRole("list", { name: "Review" })).toBeNull();
    expect(screen.queryByRole("button", { name: /^Import/ })).toBeNull();
    expect(calls).toHaveLength(0);
  });

  it("reads a library's skill folders one at a time", async () => {
    const log: string[] = [];
    const traced = (name: string, tree: Tree) => {
      const inner = dir(name, tree);
      return {
        kind: "directory",
        name,
        values: async function* () {
          log.push(`start ${name}`);
          for await (const entry of inner.values()) {
            await new Promise((resolve) => setTimeout(resolve, 0));
            yield entry;
          }
          log.push(`end ${name}`);
        },
      };
    };
    const root = {
      kind: "directory",
      name: "lib",
      values: async function* () {
        yield traced("alpha", { "SKILL.md": skillText("alpha"), a: "1", b: "2" });
        yield traced("beta", { "SKILL.md": skillText("beta"), a: "1", b: "2" });
      },
    } as unknown as FileSystemDirectoryHandle;
    await open([], {}, root);
    await add();
    await screen.findByRole("listitem", { name: "beta" });
    expect(log).toEqual(["start alpha", "end alpha", "start beta", "end beta", "start alpha", "end alpha", "start beta", "end beta"]);
  });

  it("says so when neither the folder nor a folder in it has a SKILL.md", async () => {
    await open([], {}, dir("docs", { sub: { "a.md": "x" } }));
    await add();
    expect(await screen.findByText("That folder has no SKILL.md, and no folder in it has one.")).toBeDefined();
    expect(screen.queryByRole("list", { name: "Review" })).toBeNull();
  });
});

describe("SettingsSkills review", () => {
  it("shows the frontmatter name when it differs from the folder, with quotes removed", async () => {
    await open([], {}, dir("folder", { "SKILL.md": skillText("other-name", '"') }));
    await add();
    const row = await screen.findByRole("listitem", { name: "folder" });
    expect(row.textContent).toContain("other-name");
  });

  it("does not repeat the name when it matches the folder", async () => {
    await open([], {}, dir("review", { "SKILL.md": skillText("review") }));
    await add();
    const row = await screen.findByRole("listitem", { name: "review" });
    expect(row.textContent?.match(/review/g)).toHaveLength(1);
  });

  it("says Name checked on import when no name can be read, and keeps the row importable", async () => {
    await open([], {}, dir("odd", { "SKILL.md": "no frontmatter at all" }));
    await add();
    const row = await screen.findByRole("listitem", { name: "odd" });
    expect(row.textContent).toContain("Name checked on import");
    expect(row.textContent).toContain("new");
    expect((screen.getByRole("button", { name: /^Import/ }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("marks a skill replaces when a live skill has its frontmatter name", async () => {
    await open([skill("k1", "review")], {}, dir("folder", { "SKILL.md": skillText("review") }));
    await add();
    const row = await screen.findByRole("listitem", { name: "folder" });
    expect(row.textContent).toContain("replaces");
  });

  it("keeps a row importable as new when its SKILL.md cannot be read", async () => {
    await open([], {}, dir("odd", { "SKILL.md": UNREADABLE }));
    await add();
    const row = await screen.findByRole("listitem", { name: "odd" });
    expect(row.textContent).toContain("Name checked on import");
    expect(row.textContent).toContain("new");
    expect((screen.getByRole("button", { name: /^Import/ }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("refuses a skill over the size cap with its five largest files and sizes", async () => {
    const big = { "SKILL.md": skillText("big"), a: 6 * 1024 * 1024, b: 3 * 1024 * 1024, c: 2 * 1024 * 1024, d: 1024 * 1024, e: 512 * 1024, f: 1024 };
    await open([], {}, dir("big", big));
    await add();
    const row = await screen.findByRole("listitem", { name: "big" });
    expect(row.textContent).toContain("refused");
    expect(row.textContent).toMatch(/10 MB/);
    const largest = within(row).getAllByRole("listitem").map((li) => li.textContent);
    expect(largest).toHaveLength(5);
    expect(largest[0]).toContain("a");
    expect(largest[0]).toContain("6.0 MB");
    expect((screen.getByRole("button", { name: /^Import/ }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("shows a skill over the file cap as more than 2,000 files, without a size", async () => {
    const many = Object.fromEntries(Array.from({ length: 2001 }, (_, n) => [`f${n}.md`, "x"]));
    await open([], {}, dir("many", { "SKILL.md": skillText("many"), notes: many }));
    await add();
    const row = await screen.findByRole("listitem", { name: "many" });
    expect(row.textContent).toContain("more than 2,000 files");
    expect(row.textContent).not.toContain("2,001");
    expect(row.textContent).not.toContain("2001");
    expect(row.textContent).toContain("refused");
  });

  it("refuses a skill with a path that breaks a rule and names it", async () => {
    const long = "x".repeat(150);
    await open([], {}, dir("odd", { "SKILL.md": skillText("odd"), [long]: "x" }));
    await add();
    const row = await screen.findByRole("listitem", { name: "odd" });
    expect(row.textContent).toContain("refused");
    expect(row.textContent).toContain(long);
  });

  it("closes the review with Cancel", async () => {
    await open([], {}, dir("review", { "SKILL.md": skillText("review") }));
    await add();
    await screen.findByRole("list", { name: "Review" });
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("list", { name: "Review" })).toBeNull();
  });
});

function uploads(...answers: (Response | Promise<Response>)[]) {
  const calls: { url: string; init: RequestInit }[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit = {}) => {
      calls.push({ url, init });
      const next = answers.shift();
      if (!next) throw new Error("unexpected request");
      return next;
    }),
  );
  return calls;
}

describe("SettingsSkills import", () => {
  const library = () => dir("lib", { alpha: { "SKILL.md": skillText("alpha") }, beta: { "SKILL.md": skillText("beta") }, huge: { "SKILL.md": skillText("huge"), a: 11 * 1024 * 1024 } });

  it("uploads each non-refused skill as a raw application/x-tar body", async () => {
    const calls = uploads(json(201, { id: "k1", name: "alpha", replaced: false }), json(201, { id: "k2", name: "beta", replaced: false }));
    await open([], {}, library());
    await add();
    fireEvent.click(await screen.findByRole("button", { name: /^Import/ }));
    await waitFor(() => expect(calls).toHaveLength(2));
    for (const call of calls) {
      expect(call.url).toBe("/api/skills");
      expect(call.init.method).toBe("POST");
      expect(call.init.headers).toEqual({ "content-type": "application/x-tar" });
      expect(call.init.body).toBeInstanceOf(Uint8Array);
    }
    const first = new TextDecoder().decode((calls[0]!.init.body as Uint8Array).subarray(0, 8));
    expect(first).toBe("SKILL.md");
  });

  it("uploads one at a time, shows n of m, holds its buttons while it goes, and goes on past a failed row", async () => {
    let release!: (response: Response) => void;
    const first = new Promise<Response>((resolve) => (release = resolve));
    let releaseSecond!: (response: Response) => void;
    const second = new Promise<Response>((resolve) => (releaseSecond = resolve));
    const calls = uploads(first, second);
    await open([], {}, library());
    await add();
    fireEvent.click(await screen.findByRole("button", { name: /^Import/ }));
    expect(await screen.findByText("1 of 2")).toBeDefined();
    expect(screen.getByRole("status").textContent).toBe("1 of 2");
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(calls).toHaveLength(1);
    expect((screen.getByRole("button", { name: /^Import/ }) as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByRole("button", { name: "Cancel" }) as HTMLButtonElement).disabled).toBe(true);
    expect(addButton().disabled).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: /^Import/ }));
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(calls).toHaveLength(1);
    release(json(422, { error: "SKILL.md's frontmatter has no description" }));
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(await screen.findByText("2 of 2")).toBeDefined();
    releaseSecond(json(201, { id: "k2", name: "beta", replaced: false }));
    const failed = await screen.findByRole("listitem", { name: "alpha" });
    await waitFor(() => expect(failed.textContent).toContain("SKILL.md's frontmatter has no description"));
    await waitFor(() => expect(screen.getByRole("listitem", { name: "beta" }).textContent).toContain("imported"));
  });

  it("counts an upload as imported when the folder handle cannot be kept, says so on the row, and goes on", async () => {
    vi.mocked(put).mockRejectedValueOnce(new Error("quota"));
    const calls = uploads(json(201, { id: "k1", name: "alpha", replaced: false }), json(201, { id: "k2", name: "beta", replaced: false }));
    await open([], {}, library());
    await add();
    fireEvent.click(await screen.findByRole("button", { name: /^Import/ }));
    await waitFor(() => expect(calls).toHaveLength(2));
    await waitFor(() => expect(screen.getByRole("listitem", { name: "alpha" }).textContent).toContain("imported as alpha; this browser could not keep the folder"));
    await waitFor(() => expect(screen.getByRole("listitem", { name: "beta" }).textContent).toContain("imported as beta"));
    expect(screen.getByRole("listitem", { name: "beta" }).textContent).not.toContain("could not keep");
  });

  it("stores a handle under the returned name for each success and none for a failure", async () => {
    uploads(json(422, { error: "no" }), json(201, { id: "k2", name: "beta-renamed", replaced: true }));
    const root = library();
    await open([], {}, root);
    await add();
    fireEvent.click(await screen.findByRole("button", { name: /^Import/ }));
    await waitFor(() => expect(put).toHaveBeenCalledTimes(1));
    expect(put).toHaveBeenCalledWith("beta-renamed", { handle: root, path: "beta" });
  });

  it("fails a row whose file changed since the review, keeps no handle for it, and goes on", async () => {
    const calls = uploads(json(201, { id: "k2", name: "beta", replaced: false }));
    const root = dir("lib", { alpha: { "SKILL.md": skillText("alpha"), "run.sh": CHANGED }, beta: { "SKILL.md": skillText("beta") } });
    await open([], {}, root);
    await add();
    fireEvent.click(await screen.findByRole("button", { name: /^Import/ }));
    await waitFor(() => expect(screen.getByRole("listitem", { name: "beta" }).textContent).toContain("imported as beta"));
    expect(screen.getByRole("listitem", { name: "alpha" }).textContent).toContain("run.sh changed since it was read");
    expect(calls).toHaveLength(1);
    expect(put).toHaveBeenCalledTimes(1);
    expect(put).toHaveBeenCalledWith("beta", { handle: root, path: "beta" });
  });

  it("keeps going when the page is left, and shows the progress, every outcome and a held Add skills on return", async () => {
    let release!: (response: Response) => void;
    const first = new Promise<Response>((resolve) => (release = resolve));
    const calls = uploads(first, json(201, { id: "k2", name: "beta", replaced: false }));
    await open([], {}, library());
    await add();
    fireEvent.click(await screen.findByRole("button", { name: /^Import/ }));
    expect(await screen.findByText("1 of 2")).toBeDefined();
    cleanup();
    await open();
    expect(screen.getByRole("status").textContent).toBe("1 of 2");
    expect(addButton().disabled).toBe(true);
    expect((screen.getByRole("button", { name: /^Import/ }) as HTMLButtonElement).disabled).toBe(true);
    release(json(422, { error: "SKILL.md's frontmatter has no description" }));
    await waitFor(() => expect(screen.getByRole("listitem", { name: "beta" }).textContent).toContain("imported as beta"));
    expect(screen.getByRole("listitem", { name: "alpha" }).textContent).toContain("SKILL.md's frontmatter has no description");
    expect(calls).toHaveLength(2);
    fireEvent.click(screen.getByRole("button", { name: "Done" }));
    expect(addButton().disabled).toBe(false);
  });

  it("shows on return the error of a pick that failed while the page was left", async () => {
    let fail!: (error: unknown) => void;
    const pending = new Promise<FileSystemDirectoryHandle>((_, reject) => (fail = reject));
    picker(pending);
    await open();
    await add();
    cleanup();
    await open();
    fail(new DOMException("The folder was moved", "NotFoundError"));
    expect((await screen.findByRole("alert")).textContent).toBe("The folder was moved");
    expect(addButton().disabled).toBe(false);
  });

  it("holds Add skills on return while a pick left mid-read is still being read, then shows its review", async () => {
    let answer!: (root: FileSystemDirectoryHandle) => void;
    const pending = new Promise<FileSystemDirectoryHandle>((resolve) => (answer = resolve));
    picker(pending);
    await open();
    await add();
    cleanup();
    await open();
    expect(addButton().disabled).toBe(true);
    answer(dir("review", { "SKILL.md": skillText("review") }));
    expect(await screen.findByRole("listitem", { name: "review" })).toBeDefined();
  });

  it("says on the row when an import replaced a skill of that name", async () => {
    uploads(json(201, { id: "k1", name: "review", replaced: true }));
    await open([], {}, dir("review", { "SKILL.md": "no frontmatter\n" }));
    await add();
    fireEvent.click(await screen.findByRole("button", { name: /^Import/ }));
    await waitFor(() => expect(screen.getByRole("listitem", { name: "review" }).textContent).toContain("imported as review, replacing the skill of that name"));
  });

  it("stores an empty path for a skill folder", async () => {
    uploads(json(201, { id: null, name: "review", replaced: false }));
    const root = dir("review", { "SKILL.md": skillText("review") });
    await open([], {}, root);
    await add();
    fireEvent.click(await screen.findByRole("button", { name: /^Import/ }));
    await waitFor(() => expect(put).toHaveBeenCalledWith("review", { handle: root, path: "" }));
  });

  it("offers Done when the import has finished, and closes the review with it", async () => {
    uploads(json(201, { id: "k1", name: "review", replaced: false }));
    await open([], {}, dir("review", { "SKILL.md": skillText("review") }));
    await add();
    fireEvent.click(await screen.findByRole("button", { name: /^Import/ }));
    fireEvent.click(await screen.findByRole("button", { name: "Done" }));
    expect(screen.queryByRole("list", { name: "Review" })).toBeNull();
  });
});

describe("SettingsSkills library", () => {
  it("says so when the library is empty", async () => {
    await open();
    expect(screen.getByText(/No skills/)).toBeDefined();
  });

  it("lists every skill by name with its first description line, size and command", async () => {
    await open([skill("k2", "zeta"), skill("k1", "alpha", { size: 3 * 1024 * 1024 })]);
    const rows = within(screen.getByRole("list", { name: "Library" })).getAllByRole("listitem");
    expect(rows.map((r) => r.getAttribute("aria-label"))).toEqual(["alpha", "zeta"]);
    expect(rows[0]!.textContent).toContain("First line of alpha");
    expect(rows[0]!.textContent).not.toContain("second line");
    expect(rows[0]!.textContent).toContain("3.0 MB");
    expect(rows[0]!.textContent).toContain("/foundry:alpha");
  });

  it("copies the command", async () => {
    const writeText = vi.fn(async () => {});
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
    await open([skill("k1", "alpha")]);
    fireEvent.click(screen.getByRole("button", { name: "Copy /foundry:alpha" }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith("/foundry:alpha"));
    expect(await screen.findByRole("button", { name: "Copied /foundry:alpha" })).toBeDefined();
  });

  it("selects the command and says to copy it by hand when the clipboard is refused", async () => {
    const writeText = vi.fn(async () => Promise.reject(new DOMException("denied", "NotAllowedError")));
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
    await open([skill("k1", "alpha")]);
    fireEvent.click(screen.getByRole("button", { name: "Copy /foundry:alpha" }));
    const row = screen.getByRole("listitem", { name: "alpha" });
    await waitFor(() => expect(row.textContent).toContain("Selected: press Ctrl+C or ⌘C to copy it."));
    expect(window.getSelection()?.toString()).toBe("/foundry:alpha");
    expect(screen.getByRole("button", { name: "Copy /foundry:alpha" })).toBeDefined();
  });

  it("removes a skill only after a confirm", async () => {
    const calls = uploads(new Response(null, { status: 204 }));
    await open([skill("k1", "alpha")]);
    fireEvent.click(screen.getByRole("button", { name: "Remove alpha" }));
    expect(calls).toHaveLength(0);
    fireEvent.click(screen.getByRole("button", { name: "Remove skill" }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]!.url).toBe("/api/skills/k1/remove");
    expect(calls[0]!.init.method).toBe("POST");
    expect(await screen.findByRole("button", { name: "Remove alpha" })).toBeDefined();
    expect(screen.queryByRole("button", { name: "Remove skill" })).toBeNull();
    expect(within(screen.getByRole("listitem", { name: "alpha" })).queryByRole("alert")).toBeNull();
  });

  it("backs out of a remove with Cancel", async () => {
    const calls = uploads();
    await open([skill("k1", "alpha")]);
    fireEvent.click(screen.getByRole("button", { name: "Remove alpha" }));
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.getByRole("button", { name: "Remove alpha" })).toBeDefined();
    expect(calls).toHaveLength(0);
  });

  it("shows the daemon's message when a remove is refused", async () => {
    uploads(json(404, { error: "no such skill" }));
    await open([skill("k1", "alpha")]);
    fireEvent.click(screen.getByRole("button", { name: "Remove alpha" }));
    fireEvent.click(screen.getByRole("button", { name: "Remove skill" }));
    expect(await screen.findByText("no such skill")).toBeDefined();
  });

  it("flags Duplicate name on the lower stamp of two skills with one name", async () => {
    await open([skill("k1", "alpha"), skill("k2", "alpha"), skill("k3", "solo")], {
      "skill:k1": { seq: 3, by: "m1" },
      "skill:k2": { seq: 5, by: "m2" },
      "skill:k3": { seq: 1, by: "m1" },
    });
    const flagged = screen.getAllByText("Duplicate name");
    expect(flagged).toHaveLength(1);
    const rows = within(screen.getByRole("list", { name: "Library" })).getAllByRole("listitem");
    const k1 = rows.find((r) => r.getAttribute("data-skill") === "k1")!;
    expect(k1.textContent).toContain("Duplicate name");
  });

  it("flags a skill with no stamp under a same-name skill that has one, and neither when both lack one", async () => {
    await open([skill("k1", "alpha"), skill("k2", "alpha")], { "skill:k2": { seq: 0, by: "m2" } });
    let rows = within(screen.getByRole("list", { name: "Library" })).getAllByRole("listitem");
    expect(rows.find((r) => r.getAttribute("data-skill") === "k1")!.textContent).toContain("Duplicate name");
    expect(rows.find((r) => r.getAttribute("data-skill") === "k2")!.textContent).not.toContain("Duplicate name");
    cleanup();
    await open([skill("k1", "alpha"), skill("k2", "alpha")]);
    rows = within(screen.getByRole("list", { name: "Library" })).getAllByRole("listitem");
    expect(rows.every((r) => !r.textContent?.includes("Duplicate name"))).toBe(true);
  });

  it("breaks an equal seq by the lower machine id winning", async () => {
    await open([skill("k1", "alpha"), skill("k2", "alpha")], { "skill:k1": { seq: 4, by: "m1" }, "skill:k2": { seq: 4, by: "m2" } });
    const rows = within(screen.getByRole("list", { name: "Library" })).getAllByRole("listitem");
    expect(rows.find((r) => r.getAttribute("data-skill") === "k2")!.textContent).toContain("Duplicate name");
    expect(rows.find((r) => r.getAttribute("data-skill") === "k1")!.textContent).not.toContain("Duplicate name");
  });
});
