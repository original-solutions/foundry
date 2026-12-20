import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Skill } from "./api";
import { emptyState, type MachineView } from "./fleet";
import { LESSONS_SINCE, SKILLS_SINCE } from "./generated/limits";
import type { HeldLesson } from "./generated/rest";
import { forgetAdding, SettingsSkills } from "./SettingsSkills";
import { get, put } from "./skillHandles";
import { drive, folder, type FolderTree, settings } from "./test-fixtures";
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

beforeEach(() => {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) => {
      if (url === "/api/lessons") return json(200, { lessons: [] });
      throw new Error("unexpected request");
    }),
  );
});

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

  it("leaves out the empty library's line while a pick is under review, and puts it back on Cancel", async () => {
    await open([], {}, dir("review", { "SKILL.md": skillText("review") }));
    expect(screen.getByText("No skills yet. Choose Add skills to add one.")).toBeDefined();
    await add();
    await screen.findByRole("list", { name: "Review" });
    expect(screen.queryByText("No skills yet. Choose Add skills to add one.")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(await screen.findByText("No skills yet. Choose Add skills to add one.")).toBeDefined();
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
      if (url === "/api/lessons" && (init.method ?? "GET") === "GET") return json(200, { lessons: [] });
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

  it("puts Copy back two seconds after it copied", async () => {
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText: vi.fn(async () => {}) } });
    await open([skill("k1", "alpha")]);
    fireEvent.click(screen.getByRole("button", { name: "Copy /foundry:alpha" }));
    await screen.findByRole("button", { name: "Copied /foundry:alpha" });
    expect(await screen.findByRole("button", { name: "Copy /foundry:alpha" }, { timeout: 3000 })).toBeDefined();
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

describe("SettingsSkills find", () => {
  const findField = () => screen.getByRole("searchbox", { name: "Find a skill" }) as HTMLInputElement;
  const type = (text: string) => fireEvent.change(findField(), { target: { value: text } });
  const shownNames = () => within(screen.getByRole("list", { name: "Library" })).queryAllByRole("listitem").map((li) => li.getAttribute("aria-label"));
  const three = () => [
    skill("k1", "release-notes", { description: "Write release notes from the merged pull requests\nsince the last tag." }),
    skill("k2", "accessibility-pass", { description: "Check a page against WCAG 2.2 AA." }),
    skill("k3", "api-changelog", { description: "Keep the public API changelog in step with handler changes." }),
  ];

  it("has no find field for an empty library", async () => {
    await open();
    expect(screen.queryByRole("searchbox", { name: "Find a skill" })).toBeNull();
  });

  it("counts the library while nothing is typed", async () => {
    await open(three());
    expect(findField().value).toBe("");
    expect(screen.getByRole("status", { name: "Skills shown" }).textContent).toBe("3 skills");
    expect(shownNames()).toEqual(["accessibility-pass", "api-changelog", "release-notes"]);
  });

  it("keeps the skills whose name or description holds every word, in library order, and counts them", async () => {
    await open(three());
    type("CHANGE");
    expect(shownNames()).toEqual(["api-changelog"]);
    expect(screen.getByRole("status", { name: "Skills shown" }).textContent).toBe("1 of 3 skills");
    type("notes tag");
    expect(shownNames()).toEqual(["release-notes"]);
    type("a");
    expect(shownNames()).toEqual(["accessibility-pass", "api-changelog", "release-notes"]);
    expect(screen.getByRole("status", { name: "Skills shown" }).textContent).toBe("3 of 3 skills");
  });

  it("marks the words found and shows a kept row's whole description", async () => {
    await open(three());
    const row = () => screen.getByRole("listitem", { name: "release-notes" });
    expect(row().textContent).not.toContain("since the last tag.");
    type("notes tag");
    expect(row().textContent).toContain("since the last tag.");
    expect([...row().querySelectorAll("mark")].map((m) => m.textContent)).toEqual(["notes", "notes", "tag"]);
  });

  it("says so when no skill matches, and Clear brings every skill back", async () => {
    await open(three());
    type("deploy");
    expect(screen.getByText('No skill matches "deploy".')).toBeDefined();
    expect(shownNames()).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "Clear the find" }));
    expect(findField().value).toBe("");
    expect(shownNames()).toHaveLength(3);
    expect(screen.queryByText(/No skill matches/)).toBeNull();
  });

  it("empties the field on Esc without passing the key on, and passes Esc on from an empty field", async () => {
    await open(three());
    const seen = vi.fn();
    window.addEventListener("keydown", seen);
    try {
      type("wcag");
      fireEvent.keyDown(findField(), { key: "Escape" });
      expect(findField().value).toBe("");
      expect(shownNames()).toHaveLength(3);
      expect(seen).not.toHaveBeenCalled();
      fireEvent.keyDown(findField(), { key: "Escape" });
      expect(seen).toHaveBeenCalledTimes(1);
    } finally {
      window.removeEventListener("keydown", seen);
    }
  });

  it("keeps skills with new lessons first among the ones found", async () => {
    lessonServer([held(1, "release-notes", "- a")]);
    await open(three());
    await waitFor(() => expect(shownNames()[0]).toBe("release-notes"));
    type("e");
    expect(shownNames()).toEqual(["release-notes", "accessibility-pass", "api-changelog"]);
  });
});

const lessonsOf = (tree: FolderTree) => (tree.references as FolderTree | undefined)?.["field-lessons.md"];


const held = (n: number, skillName: string, text: string, extra: Partial<HeldLesson> = {}): HeldLesson => ({
  id: n.toString(16).padStart(32, "0"),
  skill: skillName,
  text,
  session: "11111111-1111-4111-8111-111111111111",
  project: "p1",
  project_name: "demo",
  at: Date.UTC(2026, 10, 30, 12),
  exported: false,
  ...extra,
});

type Sent = { url: string; method: string; body: unknown };

function lessonServer(lessons: HeldLesson[], { exported }: { exported?: (ids: string[]) => Response | undefined } = {}) {
  const sent: Sent[] = [];
  let now = [...lessons];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit = {}) => {
      const method = init.method ?? "GET";
      const body: unknown = init.body ? JSON.parse(String(init.body)) : undefined;
      sent.push({ url, method, body });
      if (url === "/api/lessons" && method === "GET") return json(200, { lessons: now });
      if (url === "/api/lessons/exported" && method === "POST") {
        const ids = (body as { ids: string[] }).ids;
        const answer = exported?.(ids);
        if (answer) return answer;
        now = now.map((l) => (ids.includes(l.id) ? { ...l, exported: true } : l));
        return new Response(null, { status: 204 });
      }
      const removed = /^\/api\/lessons\/([0-9a-f]{32})\/remove$/.exec(url);
      if (removed && method === "POST") {
        now = now.filter((l) => l.id !== removed[1]);
        return new Response(null, { status: 204 });
      }
      throw new Error(`unexpected request ${method} ${url}`);
    }),
  );
  return {
    sent,
    posts: () => sent.filter((s) => s.method === "POST"),
    reads: () => sent.filter((s) => s.method === "GET").length,
    exportedIds: () => sent.filter((s) => s.url === "/api/lessons/exported").flatMap((s) => (s.body as { ids: string[] }).ids),
  };
}

function writable() {
  return picker(new DOMException("cancelled", "AbortError"));
}

function storeHandles(entries: Record<string, { handle: FileSystemDirectoryHandle; path: string }>) {
  vi.mocked(get).mockImplementation(async (name: string) => entries[name]);
}

const BAND = (lessons: string, skills: string) => `${lessons} in ${skills}. Write them to your skill folders, then run apply-field-lesson there and upload again.`;
const rowOf = (name: string) => screen.getByRole("listitem", { name });
const libraryNames = () => within(screen.getByRole("list", { name: "Library" })).getAllByRole("listitem").filter((li) => li.hasAttribute("data-skill")).map((li) => li.getAttribute("aria-label"));

describe("SettingsSkills lessons", () => {
  afterEach(() => {
    vi.mocked(get).mockImplementation(async () => undefined);
    vi.restoreAllMocks();
  });

  it("shows the band while any lesson is new, and none when every lesson is written", async () => {
    lessonServer([held(1, "review", "- a"), held(2, "review", "- b"), held(3, "lint", "- c"), held(4, "docs", "- d", { exported: true })]);
    await open([skill("k1", "review"), skill("k2", "lint"), skill("k3", "docs")]);
    expect(await screen.findByText(BAND("3 new lessons", "2 skills"))).toBeDefined();
    cleanup();
    lessonServer([held(1, "review", "- a"), held(4, "docs", "- d", { exported: true })]);
    await open([skill("k1", "review"), skill("k3", "docs")]);
    expect(await screen.findByText(BAND("1 new lesson", "1 skill"))).toBeDefined();
    cleanup();
    const server = lessonServer([held(4, "docs", "- d", { exported: true })]);
    await open([skill("k3", "docs")]);
    await waitFor(() => expect(server.reads()).toBe(1));
    await screen.findByText("1 written, waiting for upload");
    expect(screen.queryByText(/new lessons? in/)).toBeNull();
  });

  it("shows row chips for new, written and both, and orders rows new, then written only, then the rest", async () => {
    lessonServer([
      held(1, "gamma", "- g new"),
      held(2, "gamma", "- g old", { exported: true }),
      held(3, "gamma", "- g old 2", { exported: true }),
      held(4, "delta", "- d1"),
      held(5, "delta", "- d2"),
      held(6, "beta", "- b old", { exported: true }),
    ]);
    await open([skill("k1", "alpha"), skill("k2", "beta"), skill("k3", "gamma"), skill("k4", "delta"), skill("k5", "epsilon")]);
    await waitFor(() => expect(libraryNames()).toEqual(["delta", "gamma", "beta", "alpha", "epsilon"]));
    expect(rowOf("gamma").textContent).toContain("1 new lesson");
    expect(rowOf("gamma").textContent).toContain("2 written, waiting for upload");
    expect(rowOf("delta").textContent).toContain("2 new lessons");
    expect(rowOf("delta").textContent).not.toContain("written, waiting for upload");
    expect(rowOf("beta").textContent).toContain("1 written, waiting for upload");
    expect(rowOf("beta").textContent).not.toContain("new lesson");
    expect(rowOf("alpha").textContent).not.toMatch(/lesson|written/);
  });

  it("lists an open row's new lessons, then its written ones under Written to folder, with project and date", async () => {
    lessonServer([held(1, "review", "- fresh"), held(2, "review", "- taken", { exported: true, project_name: null, project: null })]);
    await open([skill("k1", "review")]);
    fireEvent.click(await screen.findByRole("button", { name: "Show lessons for review" }));
    const fresh = within(screen.getByRole("list", { name: "New lessons" })).getByRole("listitem");
    expect(fresh.textContent).toContain("- fresh");
    expect(fresh.textContent).toContain("demo");
    expect(fresh.textContent).toContain(new Date(Date.UTC(2026, 10, 30, 12)).toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" }));
    expect(within(rowOf("review")).getByText("Written to folder")).toBeDefined();
    const taken = within(screen.getByRole("list", { name: "Written to folder" })).getByRole("listitem");
    expect(taken.textContent).toContain("- taken");
    expect(taken.textContent).toContain("no project");
  });

  it("shows the first three lines of a lesson and expands the rest", async () => {
    lessonServer([held(1, "review", "- one\n  two\n  three\n  four")]);
    await open([skill("k1", "review")]);
    fireEvent.click(await screen.findByRole("button", { name: "Show lessons for review" }));
    const item = within(screen.getByRole("list", { name: "New lessons" })).getByRole("listitem");
    expect(item.textContent).toContain("three");
    expect(item.textContent).not.toContain("four");
    fireEvent.click(within(item).getByRole("button", { name: "Show all" }));
    expect(item.textContent).toContain("four");
  });

  it("discards a new lesson and a written one only after a confirm, then reads the list again", async () => {
    const server = lessonServer([held(1, "review", "- fresh"), held(2, "review", "- taken", { exported: true })]);
    await open([skill("k1", "review")]);
    fireEvent.click(await screen.findByRole("button", { name: "Show lessons for review" }));
    for (const [list, n] of [["New lessons", 1], ["Written to folder", 2]] as const) {
      const item = within(screen.getByRole("list", { name: list })).getByRole("listitem");
      fireEvent.click(within(item).getByRole("button", { name: "Discard" }));
      expect(server.posts()).toHaveLength(n - 1);
      const before = server.reads();
      fireEvent.click(within(item).getByRole("button", { name: "Discard lesson" }));
      await waitFor(() => expect(server.posts()).toHaveLength(n));
      expect(server.posts()[n - 1]!.url).toBe(`/api/lessons/${held(n, "review", "").id}/remove`);
      await waitFor(() => expect(server.reads()).toBeGreaterThan(before));
      await waitFor(() => expect(screen.queryByRole("list", { name: list })).toBeNull());
    }
  });

  it("backs out of a discard with Cancel", async () => {
    const server = lessonServer([held(1, "review", "- fresh")]);
    await open([skill("k1", "review")]);
    fireEvent.click(await screen.findByRole("button", { name: "Show lessons for review" }));
    const item = within(screen.getByRole("list", { name: "New lessons" })).getByRole("listitem");
    fireEvent.click(within(item).getByRole("button", { name: "Discard" }));
    fireEvent.click(within(item).getByRole("button", { name: "Cancel" }));
    expect(within(item).getByRole("button", { name: "Discard" })).toBeDefined();
    expect(server.posts()).toHaveLength(0);
  });

  it("writes only new lessons to the stored skill folder, skips text already there, and exports after the file closes", async () => {
    writable();
    let close!: () => void;
    const at = drive({ closing: new Promise<void>((resolve) => (close = resolve)) });
    const tree: FolderTree = { "SKILL.md": "x", references: { "field-lessons.md": "# review field lessons\n- already\n" } };
    storeHandles({ review: { handle: folder("review", tree, at), path: "" } });
    const server = lessonServer([held(1, "review", "- already"), held(2, "review", "- fresh"), held(3, "review", "- old written", { exported: true })]);
    await open([skill("k1", "review")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write 2 lessons to folder" }));
    await waitFor(() => expect(at.asked.map((a) => a.folder)).toEqual(["review"]));
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(server.posts()).toHaveLength(0);
    close();
    await waitFor(() => expect(server.posts()).toHaveLength(1));
    expect(lessonsOf(tree)).toBe("# review field lessons\n- already\n\n- fresh");
    expect(server.posts()[0]).toEqual({ url: "/api/lessons/exported", method: "POST", body: { ids: [held(1, "", "").id, held(2, "", "").id] } });
    expect(await within(rowOf("review")).findByText("Wrote 2 lessons to field-lessons.md")).toBeDefined();
    expect(put).not.toHaveBeenCalled();
  });

  it("disables a row's Write button while its write runs, so a second click writes and exports nothing more", async () => {
    writable();
    let close!: () => void;
    const at = drive({ closing: new Promise<void>((resolve) => (close = resolve)) });
    const tree: FolderTree = { "SKILL.md": "x" };
    storeHandles({ review: { handle: folder("review", tree, at), path: "" } });
    const server = lessonServer([held(1, "review", "- fresh")]);
    await open([skill("k1", "review")]);
    const write = await screen.findByRole("button", { name: "Write 1 lesson to folder" });
    fireEvent.click(write);
    await waitFor(() => expect(at.opened).toBe(1));
    expect((write as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(write);
    close();
    expect(await within(rowOf("review")).findByText("Wrote 1 lesson to field-lessons.md")).toBeDefined();
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(at.opened).toBe(1);
    expect(lessonsOf(tree)).toBe("# review field lessons\n\n- fresh");
    expect(server.exportedIds()).toEqual([held(1, "", "").id]);
  });

  it("holds every skill Write all will write from the start, so a later row's button cannot start a second write", async () => {
    writable();
    let close!: () => void;
    const at = drive({ closing: new Promise<void>((resolve) => (close = resolve)) });
    const review: FolderTree = { "SKILL.md": "x" };
    const lint: FolderTree = { "SKILL.md": "x" };
    storeHandles({ review: { handle: folder("review", review, at), path: "" }, lint: { handle: folder("lint", lint, at), path: "" } });
    const server = lessonServer([held(1, "review", "- a"), held(2, "lint", "- b")]);
    await open([skill("k1", "review"), skill("k2", "lint")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write all" }));
    await waitFor(() => expect(at.opened).toBe(1));
    const rowButtons = [within(rowOf("review")).getByRole("button", { name: "Write 1 lesson to folder" }), within(rowOf("lint")).getByRole("button", { name: "Write 1 lesson to folder" })];
    expect(rowButtons.map((b) => (b as HTMLButtonElement).disabled)).toEqual([true, true]);
    for (const b of rowButtons) fireEvent.click(b);
    close();
    expect(await screen.findByText("Wrote 2 lessons to 2 skills.")).toBeDefined();
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(at.opened).toBe(2);
    expect([lessonsOf(review), lessonsOf(lint)]).toEqual(["# review field lessons\n\n- a", "# lint field lessons\n\n- b"]);
    expect([...server.exportedIds()].sort()).toEqual([held(1, "", "").id, held(2, "", "").id]);
  });

  it("disables Write all while a row's write runs", async () => {
    writable();
    let close!: () => void;
    const at = drive({ closing: new Promise<void>((resolve) => (close = resolve)) });
    storeHandles({ review: { handle: folder("review", { "SKILL.md": "x" }, at), path: "" }, lint: { handle: folder("lint", { "SKILL.md": "x" }, drive()), path: "" } });
    const server = lessonServer([held(1, "review", "- a"), held(2, "lint", "- b")]);
    await open([skill("k1", "review"), skill("k2", "lint")]);
    const all = await screen.findByRole("button", { name: "Write all" });
    fireEvent.click(within(rowOf("review")).getByRole("button", { name: "Write 1 lesson to folder" }));
    await waitFor(() => expect(at.opened).toBe(1));
    expect((all as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(all);
    close();
    expect(await within(rowOf("review")).findByText("Wrote 1 lesson to field-lessons.md")).toBeDefined();
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(at.opened).toBe(1);
    expect(server.exportedIds()).toEqual([held(1, "", "").id]);
  });

  it("shows a failed write on the row and exports nothing", async () => {
    writable();
    const tree: FolderTree = { "SKILL.md": "x", references: { "field-lessons.md": "# r\n" } };
    storeHandles({ review: { handle: folder("review", tree, drive({ failWrite: new DOMException("The disk is full.", "QuotaExceededError") })), path: "" } });
    const server = lessonServer([held(1, "review", "- fresh")]);
    await open([skill("k1", "review")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write 1 lesson to folder" }));
    expect((await within(rowOf("review")).findByRole("alert")).textContent).toBe("The disk is full.");
    expect(server.posts()).toHaveLength(0);
    expect(lessonsOf(tree)).toBe("# r\n");
  });

  it("shows denied permission on the row and exports nothing", async () => {
    writable();
    const tree: FolderTree = { "SKILL.md": "x" };
    storeHandles({ review: { handle: folder("review", tree, drive({ permission: "denied" })), path: "" } });
    const server = lessonServer([held(1, "review", "- fresh")]);
    await open([skill("k1", "review")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write 1 lesson to folder" }));
    expect((await within(rowOf("review")).findByRole("alert")).textContent).toBe("This browser may not write to review.");
    expect(server.posts()).toHaveLength(0);
  });

  it("resolves a library handle's relative path", async () => {
    writable();
    const lib: FolderTree = { review: { "SKILL.md": "x" }, other: { "SKILL.md": "x" } };
    storeHandles({ review: { handle: folder("lib", lib, drive()), path: "review" } });
    const server = lessonServer([held(1, "review", "- fresh")]);
    await open([skill("k1", "review")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write 1 lesson to folder" }));
    await waitFor(() => expect(server.posts()).toHaveLength(1));
    expect(lessonsOf(lib.review as FolderTree)).toBe("# review field lessons\n\n- fresh");
    expect(lib.references).toBeUndefined();
  });

  it("opens the picker when this browser has no handle, and uses a skill folder once without storing it", async () => {
    const tree: FolderTree = { "SKILL.md": "x" };
    const show = picker(folder("review", tree, drive()));
    const server = lessonServer([held(1, "review", "- fresh")]);
    await open([skill("k1", "review")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write 1 lesson to folder" }));
    await waitFor(() => expect(server.posts()).toHaveLength(1));
    expect(show).toHaveBeenCalledTimes(1);
    expect(show).toHaveBeenCalledWith({ mode: "readwrite" });
    expect(lessonsOf(tree)).toBe("# review field lessons\n\n- fresh");
    expect(put).not.toHaveBeenCalled();
  });

  it("accepts a re-picked library folder holding <name>/SKILL.md", async () => {
    const lib: FolderTree = { review: { "SKILL.md": "x" } };
    picker(folder("lib", lib, drive()));
    const server = lessonServer([held(1, "review", "- fresh")]);
    await open([skill("k1", "review")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write 1 lesson to folder" }));
    await waitFor(() => expect(server.posts()).toHaveLength(1));
    expect(lessonsOf(lib.review as FolderTree)).toBe("# review field lessons\n\n- fresh");
  });

  it("refuses a re-picked folder with neither SKILL.md nor <name>/SKILL.md", async () => {
    picker(folder("lib", { other: { "SKILL.md": "x" } }, drive()));
    const server = lessonServer([held(1, "review", "- fresh")]);
    await open([skill("k1", "review")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write 1 lesson to folder" }));
    expect((await within(rowOf("review")).findByRole("alert")).textContent).toBe("That folder has neither SKILL.md nor review/SKILL.md.");
    expect(server.posts()).toHaveLength(0);
  });

  it("uses a re-picked folder whose SKILL.md names the skill, whatever the folder is called", async () => {
    const tree: FolderTree = { "SKILL.md": "---\nname: review\n---\n" };
    picker(folder("review-v2", tree, drive()));
    const server = lessonServer([held(1, "review", "- fresh")]);
    await open([skill("k1", "review")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write 1 lesson to folder" }));
    await waitFor(() => expect(server.posts()).toHaveLength(1));
    expect(lessonsOf(tree)).toBe("# review field lessons\n\n- fresh");
  });

  it("uses a re-picked folder named like the skill whose SKILL.md cannot be read", async () => {
    const tree: FolderTree = { "SKILL.md": "x" };
    const base = folder("review", tree, drive());
    const unreadable = { kind: "file", name: "SKILL.md", getFile: async () => Promise.reject(new DOMException("locked", "NotReadableError")) };
    picker({ ...base, getFileHandle: async (n: string, options?: { create?: boolean }) => (n === "SKILL.md" ? unreadable : base.getFileHandle(n, options)) } as unknown as FileSystemDirectoryHandle);
    const server = lessonServer([held(1, "review", "- fresh")]);
    await open([skill("k1", "review")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write 1 lesson to folder" }));
    await waitFor(() => expect(server.posts()).toHaveLength(1));
    expect(lessonsOf(tree)).toBe("# review field lessons\n\n- fresh");
  });

  it("uses a re-picked library folder whose own SKILL.md names another skill", async () => {
    const lib: FolderTree = { "SKILL.md": "---\nname: tools\n---\n", review: { "SKILL.md": "x" } };
    picker(folder("lib", lib, drive()));
    const server = lessonServer([held(1, "review", "- fresh")]);
    await open([skill("k1", "review")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write 1 lesson to folder" }));
    await waitFor(() => expect(server.posts()).toHaveLength(1));
    expect(lessonsOf(lib.review as FolderTree)).toBe("# review field lessons\n\n- fresh");
    expect(lib.references).toBeUndefined();
  });

  it("uses a re-picked library folder whose <name>/SKILL.md names the skill", async () => {
    const lib: FolderTree = { review: { "SKILL.md": "---\nname: review\n---\n" } };
    picker(folder("lib", lib, drive()));
    const server = lessonServer([held(1, "review", "- fresh")]);
    await open([skill("k1", "review")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write 1 lesson to folder" }));
    await waitFor(() => expect(server.posts()).toHaveLength(1));
    expect(lessonsOf(lib.review as FolderTree)).toBe("# review field lessons\n\n- fresh");
  });

  it("refuses a re-picked folder whose SKILL.md names another skill", async () => {
    const tree: FolderTree = { "SKILL.md": "---\nname: lint\n---\n" };
    picker(folder("review", tree, drive()));
    const server = lessonServer([held(1, "review", "- fresh")]);
    await open([skill("k1", "review")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write 1 lesson to folder" }));
    expect((await within(rowOf("review")).findByRole("alert")).textContent).toBe("That folder holds the skill lint, not review.");
    expect(tree).toEqual({ "SKILL.md": "---\nname: lint\n---\n" });
    expect(server.posts()).toHaveLength(0);
  });

  it("refuses a re-picked folder not named like the skill whose SKILL.md gives no readable name", async () => {
    picker(folder("notes", { "SKILL.md": "x" }, drive()));
    const server = lessonServer([held(1, "review", "- fresh")]);
    await open([skill("k1", "review")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write 1 lesson to folder" }));
    expect((await within(rowOf("review")).findByRole("alert")).textContent).toBe("That folder's SKILL.md gives no skill name this page can read, and the folder is not named review.");
    expect(server.posts()).toHaveLength(0);
  });

  it("refuses a re-picked library folder whose <name>/SKILL.md names another skill", async () => {
    picker(folder("lib", { review: { "SKILL.md": "---\nname: lint\n---\n" } }, drive()));
    const server = lessonServer([held(1, "review", "- fresh")]);
    await open([skill("k1", "review")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write 1 lesson to folder" }));
    expect((await within(rowOf("review")).findByRole("alert")).textContent).toBe("That folder's review/SKILL.md holds the skill lint, not review.");
    expect(server.posts()).toHaveLength(0);
  });

  it("opens the picker when the stored handle's folder is gone", async () => {
    const tree: FolderTree = { "SKILL.md": "x" };
    const show = picker(folder("review", tree, drive()));
    storeHandles({ review: { handle: folder("lib", {}, drive()), path: "review" } });
    const server = lessonServer([held(1, "review", "- fresh")]);
    await open([skill("k1", "review")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write 1 lesson to folder" }));
    await waitFor(() => expect(server.posts()).toHaveLength(1));
    expect(show).toHaveBeenCalledTimes(1);
    expect(lessonsOf(tree)).toBe("# review field lessons\n\n- fresh");
  });

  it("does nothing when the picker is cancelled", async () => {
    const show = writable();
    const server = lessonServer([held(1, "review", "- fresh")]);
    await open([skill("k1", "review")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write 1 lesson to folder" }));
    await waitFor(() => expect(show).toHaveBeenCalled());
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.queryByText(/^Wrote/)).toBeNull();
    expect(server.posts()).toHaveLength(0);
  });

  it("writes every reachable skill with Write all, opens no picker, and says how many were not written", async () => {
    const show = writable();
    const tree: FolderTree = { "SKILL.md": "x" };
    storeHandles({ review: { handle: folder("review", tree, drive()), path: "" } });
    const server = lessonServer([held(1, "review", "- a"), held(2, "review", "- b"), held(3, "lint", "- c")]);
    await open([skill("k1", "review"), skill("k2", "lint")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write all" }));
    expect((await screen.findByText("Wrote 2 lessons to 1 skill. 1 skill was not written.")).getAttribute("role")).toBe("status");
    expect(show).not.toHaveBeenCalled();
    expect(lessonsOf(tree)).toBe("# review field lessons\n\n- a\n\n- b");
    expect(server.exportedIds()).toEqual([held(1, "", "").id, held(2, "", "").id]);
    const lintWrite = within(rowOf("lint")).getByRole("button", { name: "Write 1 lesson to folder" });
    expect((lintWrite as HTMLButtonElement).disabled).toBe(false);
    const lint: FolderTree = { "SKILL.md": "x" };
    picker(folder("lint", lint, drive()));
    fireEvent.click(lintWrite);
    expect(await within(rowOf("lint")).findByText("Wrote 1 lesson to field-lessons.md")).toBeDefined();
    expect(lessonsOf(lint)).toBe("# lint field lessons\n\n- c");
    expect(server.exportedIds()).toEqual([held(1, "", "").id, held(2, "", "").id, held(3, "", "").id]);
  });

  it("asks once for a library with Write all, and leaves out the second sentence when every skill was written", async () => {
    writable();
    const at = drive();
    const lib: FolderTree = { review: { "SKILL.md": "x" }, lint: { "SKILL.md": "x" } };
    storeHandles({ review: { handle: folder("lib", lib, at), path: "review" }, lint: { handle: folder("lib", lib, at), path: "lint" } });
    const server = lessonServer([held(1, "review", "- a"), held(2, "lint", "- b"), held(3, "lint", "- c")]);
    await open([skill("k1", "review"), skill("k2", "lint")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write all" }));
    expect(await screen.findByText("Wrote 3 lessons to 2 skills.")).toBeDefined();
    expect(at.asked.map((a) => a.folder)).toEqual(["lib"]);
    expect(server.posts().map((p) => (p.body as { ids: string[] }).ids)).toEqual([[held(2, "", "").id, held(3, "", "").id], [held(1, "", "").id]]);
  });

  it("does not show Write all for one skill with new lessons", async () => {
    writable();
    lessonServer([held(1, "review", "- a"), held(2, "review", "- b")]);
    await open([skill("k1", "review"), skill("k2", "lint")]);
    await screen.findByText(BAND("2 new lessons", "1 skill"));
    expect(screen.queryByRole("button", { name: "Write all" })).toBeNull();
  });

  it("downloads the bytes Write to folder would append where File System Access is missing, then marks them written", async () => {
    let blob: Blob | undefined;
    vi.spyOn(URL, "createObjectURL").mockImplementation((b: Blob | MediaSource) => {
      blob = b as Blob;
      return "blob:lessons";
    });
    const revoke = vi.spyOn(URL, "revokeObjectURL").mockImplementation(() => {});
    const clicked: { name: string; attached: boolean }[] = [];
    vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (this: HTMLAnchorElement) {
      clicked.push({ name: this.download, attached: this.isConnected });
    });
    const server = lessonServer([held(1, "review", "- a"), held(2, "review", "- b\n  more"), held(3, "review", "- old", { exported: true })]);
    await open([skill("k1", "review")]);
    const button = await screen.findByRole("button", { name: "Download 2 lessons" });
    expect(button.getAttribute("title")).toBe("The next upload drops downloaded lessons, whether or not they were pasted.");
    fireEvent.click(button);
    await waitFor(() => expect(server.posts()).toHaveLength(1));
    expect(clicked).toEqual([{ name: "review-field-lessons.md", attached: true }]);
    expect(document.querySelector('a[download="review-field-lessons.md"]')).toBeNull();
    expect(await blob!.text()).toBe("\n- a\n\n- b\n  more");
    expect(server.exportedIds()).toEqual([held(1, "", "").id, held(2, "", "").id]);
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(revoke).not.toHaveBeenCalled();
    expect(await within(rowOf("review")).findByText("Downloaded 2 lessons to review-field-lessons.md")).toBeDefined();
  });

  it("shows a refused export after a download on the row, after the file was handed over, and leaves the lessons new", async () => {
    vi.spyOn(URL, "createObjectURL").mockImplementation(() => "blob:lessons");
    vi.spyOn(URL, "revokeObjectURL").mockImplementation(() => {});
    const server = lessonServer([held(1, "review", "- a")], { exported: () => json(503, { error: "the coordinator is away" }) });
    const postsAtClick: number[] = [];
    vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {
      postsAtClick.push(server.posts().length);
    });
    await open([skill("k1", "review")]);
    fireEvent.click(await screen.findByRole("button", { name: "Download 1 lesson" }));
    expect((await within(rowOf("review")).findByRole("alert")).textContent).toBe("the coordinator is away");
    expect(postsAtClick).toEqual([0]);
    expect(server.exportedIds()).toEqual([held(1, "", "").id]);
    expect(within(rowOf("review")).queryByText(/^Downloaded/)).toBeNull();
    expect(within(rowOf("review")).getByText("1 new lesson")).toBeDefined();
    expect(within(rowOf("review")).getByRole("button", { name: "Download 1 lesson" })).toBeDefined();
  });

  it("offers Download on every row and no Write all where File System Access is missing", async () => {
    lessonServer([held(1, "review", "- a"), held(2, "lint", "- b")]);
    await open([skill("k1", "review"), skill("k2", "lint")]);
    await screen.findByText(BAND("2 new lessons", "2 skills"));
    expect(within(rowOf("review")).getByRole("button", { name: "Download 1 lesson" })).toBeDefined();
    expect(within(rowOf("lint")).getByRole("button", { name: "Download 1 lesson" })).toBeDefined();
    expect(screen.queryByRole("button", { name: "Write all" })).toBeNull();
    expect(screen.queryByRole("button", { name: /to folder$/ })).toBeNull();
  });

  it("leaves a page with no lessons unchanged", async () => {
    writable();
    const server = lessonServer([]);
    await open([skill("k1", "review")]);
    await waitFor(() => expect(server.reads()).toBe(1));
    expect(screen.queryByText(/lesson/)).toBeNull();
    expect(within(rowOf("review")).getAllByRole("button").map((b) => b.textContent)).toEqual(["Copy", "Remove"]);
    cleanup();
    lessonServer([]);
    await open([]);
    expect(screen.getByText("No skills yet. Choose Add skills to add one.")).toBeDefined();
    expect(screen.queryByText(/lesson/)).toBeNull();
  });

  it("counts a fresh lesson whose skill the library does not hold", async () => {
    lessonServer([held(1, "gone", "- a"), held(2, "review", "- b")]);
    await open([skill("k1", "review")]);
    expect(await screen.findByText(BAND("2 new lessons", "2 skills"))).toBeDefined();
    expect(rowOf("review").textContent).toContain("1 new lesson");
  });

  it("shows a failed close on the row and exports nothing", async () => {
    writable();
    const tree: FolderTree = { "SKILL.md": "x", references: { "field-lessons.md": "# r\n" } };
    storeHandles({ review: { handle: folder("review", tree, drive({ failClose: new DOMException("The disk is full.", "QuotaExceededError") })), path: "" } });
    const server = lessonServer([held(1, "review", "- fresh")]);
    await open([skill("k1", "review")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write 1 lesson to folder" }));
    expect((await within(rowOf("review")).findByRole("alert")).textContent).toBe("The disk is full.");
    expect(server.posts()).toHaveLength(0);
    expect(lessonsOf(tree)).toBe("# r\n");
  });

  it("shows a refused export on the row, and leaves the lessons new", async () => {
    writable();
    const tree: FolderTree = { "SKILL.md": "x" };
    storeHandles({ review: { handle: folder("review", tree, drive()), path: "" } });
    lessonServer([held(1, "review", "- fresh")], { exported: () => json(503, { error: "the coordinator is away" }) });
    await open([skill("k1", "review")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write 1 lesson to folder" }));
    expect((await within(rowOf("review")).findByRole("alert")).textContent).toBe("the coordinator is away");
    expect(within(rowOf("review")).queryByText(/^Wrote/)).toBeNull();
    expect(lessonsOf(tree)).toBe("# review field lessons\n\n- fresh");
    expect(within(rowOf("review")).getByRole("button", { name: "Write 1 lesson to folder" })).toBeDefined();
  });

  it("does not append a lesson with no marker again when Write is retried after a refused export", async () => {
    writable();
    const tree: FolderTree = { "SKILL.md": "x", references: { "field-lessons.md": "# review field lessons\n- a\n" } };
    storeHandles({ review: { handle: folder("review", tree, drive()), path: "" } });
    let refusals = 1;
    const server = lessonServer([held(1, "review", "  also pin node 20")], { exported: () => (refusals-- > 0 ? json(503, { error: "the coordinator is away" }) : undefined) });
    await open([skill("k1", "review")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write 1 lesson to folder" }));
    expect((await within(rowOf("review")).findByRole("alert")).textContent).toBe("the coordinator is away");
    fireEvent.click(within(rowOf("review")).getByRole("button", { name: "Write 1 lesson to folder" }));
    expect(await within(rowOf("review")).findByText("Wrote 1 lesson to field-lessons.md")).toBeDefined();
    expect(lessonsOf(tree)).toBe("# review field lessons\n- a\n\n  also pin node 20");
    expect(server.exportedIds()).toEqual([held(1, "", "").id, held(1, "", "").id]);
  });

  it("reads the list again after a write, and the row then shows the lessons as written", async () => {
    writable();
    storeHandles({ review: { handle: folder("review", { "SKILL.md": "x" }, drive()), path: "" } });
    const server = lessonServer([held(1, "review", "- a"), held(2, "review", "- b")]);
    await open([skill("k1", "review")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write 2 lessons to folder" }));
    await waitFor(() => expect(rowOf("review").textContent).toContain("2 written, waiting for upload"));
    expect(server.reads()).toBe(2);
    expect(within(rowOf("review")).queryByRole("button", { name: /to folder$/ })).toBeNull();
    expect(screen.queryByText(/new lessons? in/)).toBeNull();
  });

  it("reads the list again after Write all", async () => {
    writable();
    storeHandles({ review: { handle: folder("review", { "SKILL.md": "x" }, drive()), path: "" }, lint: { handle: folder("lint", { "SKILL.md": "x" }, drive()), path: "" } });
    const server = lessonServer([held(1, "review", "- a"), held(2, "lint", "- b")]);
    await open([skill("k1", "review"), skill("k2", "lint")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write all" }));
    await screen.findByText("Wrote 2 lessons to 2 skills.");
    await waitFor(() => expect(rowOf("lint").textContent).toContain("1 written, waiting for upload"));
    expect(server.reads()).toBe(2);
  });

  it("reads the list again when the settings change", async () => {
    const server = lessonServer([]);
    function Harness() {
      const [seq, setSeq] = useState(1);
      const state = { ...emptyState, synced: true, settings: settings({ seq, skills: { k1: skill("k1", "review") } }) };
      return (
        <>
          <button type="button" onClick={() => setSeq((n) => n + 1)}>
            Settings change
          </button>
          <SettingsSkills {...pageProps({ state })} />
        </>
      );
    }
    await renderApp(<Harness />);
    await waitFor(() => expect(server.reads()).toBe(1));
    fireEvent.click(screen.getByRole("button", { name: "Settings change" }));
    await waitFor(() => expect(server.reads()).toBe(2));
  });

  it("counts a Write all skill whose permission is denied as not written, shows its error, and exports only the others", async () => {
    writable();
    const review: FolderTree = { "SKILL.md": "x" };
    storeHandles({ review: { handle: folder("review", review, drive()), path: "" }, lint: { handle: folder("lint", { "SKILL.md": "x" }, drive({ permission: "denied" })), path: "" } });
    const server = lessonServer([held(1, "review", "- a"), held(2, "lint", "- b")]);
    await open([skill("k1", "review"), skill("k2", "lint")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write all" }));
    expect(await screen.findByText("Wrote 1 lesson to 1 skill. 1 skill was not written.")).toBeDefined();
    expect(within(rowOf("lint")).getByRole("alert").textContent).toBe("This browser may not write to lint.");
    expect(server.exportedIds()).toEqual([held(1, "", "").id]);
    expect(lessonsOf(review)).toBe("# review field lessons\n\n- a");
    expect((within(rowOf("lint")).getByRole("button", { name: "Write 1 lesson to folder" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("counts a Write all skill whose close fails as not written, and exports nothing for it", async () => {
    writable();
    storeHandles({ review: { handle: folder("review", { "SKILL.md": "x" }, drive()), path: "" }, lint: { handle: folder("lint", { "SKILL.md": "x" }, drive({ failClose: new Error("The disk is full.") })), path: "" } });
    const server = lessonServer([held(1, "review", "- a"), held(2, "lint", "- b")]);
    await open([skill("k1", "review"), skill("k2", "lint")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write all" }));
    expect(await screen.findByText("Wrote 1 lesson to 1 skill. 1 skill was not written.")).toBeDefined();
    expect(within(rowOf("lint")).getByRole("alert").textContent).toBe("The disk is full.");
    expect(server.exportedIds()).toEqual([held(1, "", "").id]);
    expect((within(rowOf("lint")).getByRole("button", { name: "Write 1 lesson to folder" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("counts a Write all skill whose export is refused after its file closed as not written, and shows the refusal on its row", async () => {
    writable();
    const lint: FolderTree = { "SKILL.md": "x" };
    storeHandles({ review: { handle: folder("review", { "SKILL.md": "x" }, drive()), path: "" }, lint: { handle: folder("lint", lint, drive()), path: "" } });
    const refused = held(2, "", "").id;
    const server = lessonServer([held(1, "review", "- a"), held(2, "lint", "- b")], { exported: (ids) => (ids.includes(refused) ? json(503, { error: "the coordinator is away" }) : undefined) });
    await open([skill("k1", "review"), skill("k2", "lint")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write all" }));
    expect(await screen.findByText("Wrote 1 lesson to 1 skill. 1 skill was not written.")).toBeDefined();
    expect(within(rowOf("lint")).getByRole("alert").textContent).toBe("the coordinator is away");
    expect(lessonsOf(lint)).toBe("# lint field lessons\n\n- b");
    expect([...server.exportedIds()].sort()).toEqual([held(1, "", "").id, refused]);
    expect(await within(rowOf("lint")).findByRole("button", { name: "Write 1 lesson to folder" })).toBeDefined();
  });

  it("leaves Write all enabled after a run that leaves two skills unwritten", async () => {
    const show = writable();
    storeHandles({ review: { handle: folder("review", { "SKILL.md": "x" }, drive()), path: "" } });
    const server = lessonServer([held(1, "review", "- a"), held(2, "lint", "- b"), held(3, "docs", "- c")]);
    await open([skill("k1", "review"), skill("k2", "lint"), skill("k3", "docs")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write all" }));
    expect(await screen.findByText("Wrote 1 lesson to 1 skill. 2 skills were not written.")).toBeDefined();
    await screen.findByText(BAND("2 new lessons", "2 skills"));
    expect((screen.getByRole("button", { name: "Write all" }) as HTMLButtonElement).disabled).toBe(false);
    expect(show).not.toHaveBeenCalled();
    expect(server.exportedIds()).toEqual([held(1, "", "").id]);
  });

  it("counts a Write all skill whose stored folder is gone as not written, with no error, and keeps its button", async () => {
    const show = writable();
    storeHandles({ review: { handle: folder("review", { "SKILL.md": "x" }, drive()), path: "" }, lint: { handle: folder("lib", {}, drive()), path: "lint" } });
    const server = lessonServer([held(1, "review", "- a"), held(2, "lint", "- b")]);
    await open([skill("k1", "review"), skill("k2", "lint")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write all" }));
    expect(await screen.findByText("Wrote 1 lesson to 1 skill. 1 skill was not written.")).toBeDefined();
    expect(within(rowOf("lint")).queryByRole("alert")).toBeNull();
    expect(show).not.toHaveBeenCalled();
    expect(server.exportedIds()).toEqual([held(1, "", "").id]);
    expect((within(rowOf("lint")).getByRole("button", { name: "Write 1 lesson to folder" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("asks for another click when the picker refuses to open after the stored folder was gone", async () => {
    picker(new DOMException("Must be handling a user gesture to show a file picker.", "SecurityError"));
    storeHandles({ review: { handle: folder("lib", {}, drive()), path: "review" } });
    const server = lessonServer([held(1, "review", "- fresh")]);
    await open([skill("k1", "review")]);
    fireEvent.click(await screen.findByRole("button", { name: "Write 1 lesson to folder" }));
    expect((await within(rowOf("review")).findByRole("alert")).textContent).toBe("This browser could not open the folder picker from that click. Choose Write 1 lesson to folder again to pick the skill's folder.");
    expect(server.posts()).toHaveLength(0);
  });

  it("says so when the lessons cannot be read", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => json(500, { error: "the store is locked" })),
    );
    await open([skill("k1", "review")]);
    expect((await screen.findByRole("alert")).textContent).toBe("Could not read the lessons: the store is locked");
  });

  it("shows the daemon's message when a discard is refused", async () => {
    const server = lessonServer([held(1, "review", "- fresh")]);
    await open([skill("k1", "review")]);
    vi.mocked(fetch).mockImplementationOnce(async () => json(404, { error: "no such lesson" }));
    fireEvent.click(await screen.findByRole("button", { name: "Show lessons for review" }));
    const item = within(screen.getByRole("list", { name: "New lessons" })).getByRole("listitem");
    fireEvent.click(within(item).getByRole("button", { name: "Discard" }));
    fireEvent.click(within(item).getByRole("button", { name: "Discard lesson" }));
    expect((await within(item).findByRole("alert")).textContent).toBe("no such lesson");
    expect(server.posts()).toHaveLength(0);
  });
});

describe("SettingsSkills setting access", () => {
  const PEER = "machine-2";
  const view = (id: string, acting = false): MachineView => ({ id, name: id, listed: true, status: "online", acting, sample: { update_refused: null, version: null, update_ready: null }, workspaces: [] });
  const skillReason = `A skill can be edited once the acting coordinator speaks protocol ${SKILLS_SINCE}`;
  const lessonReason = `A lesson can be edited once the acting coordinator speaks protocol ${LESSONS_SINCE}`;

  afterEach(() => {
    vi.mocked(get).mockImplementation(async () => undefined);
    vi.restoreAllMocks();
  });

  async function behind(coordinator: number) {
    picker(dir("lib", { one: { "SKILL.md": skillText("one") } }));
    const server = lessonServer([held(1, "review", "- a"), held(2, "lint", "- b")]);
    const state = { ...emptyState, synced: true, settings: settings({ skills: { k1: skill("k1", "review"), k2: skill("k2", "lint") } }), protocol: 33, protocols: { [PEER]: coordinator } };
    await renderApp(<SettingsSkills {...pageProps({ state, machines: [view("machine-1"), view(PEER, true)], here: "machine-1" })} />);
    await screen.findByText(BAND("2 new lessons", "2 skills"));
    return server;
  }

  it("disables Add skills and each Remove, says why on each skill's row, and a click sends nothing", async () => {
    const server = await behind(SKILLS_SINCE - 1);
    expect(addButton().disabled).toBe(true);
    expect(screen.getAllByText(skillReason).length).toBeGreaterThan(0);
    const remove = within(rowOf("review")).getByRole("button", { name: "Remove review" }) as HTMLButtonElement;
    expect(remove.disabled).toBe(true);
    expect(within(rowOf("review")).getByText(skillReason)).toBeDefined();
    fireEvent.click(remove);
    fireEvent.click(addButton());
    expect(within(rowOf("review")).queryByRole("button", { name: "Remove skill" })).toBeNull();
    expect(shown).not.toHaveBeenCalled();
    expect(server.posts()).toEqual([]);
  });

  it("disables writing and discarding lessons, with the lesson reason on the row, while skills stay editable, and a click sends nothing", async () => {
    const server = await behind(SKILLS_SINCE);
    expect(addButton().disabled).toBe(false);
    expect(screen.queryByText(skillReason)).toBeNull();
    const review = rowOf("review");
    expect((within(review).getByRole("button", { name: "Remove review" }) as HTMLButtonElement).disabled).toBe(false);
    const write = within(review).getByRole("button", { name: "Write 1 lesson to folder" }) as HTMLButtonElement;
    expect(write.disabled).toBe(true);
    expect(within(review).getByText(lessonReason)).toBeDefined();
    expect((screen.getByRole("button", { name: "Write all" }) as HTMLButtonElement).disabled).toBe(true);
    expect(within(screen.getByRole("region", { name: "Lessons to write" })).getByText(lessonReason)).toBeDefined();
    fireEvent.click(within(review).getByRole("button", { name: "Show lessons for review" }));
    const discard = within(within(review).getByRole("list", { name: "New lessons" })).getByRole("button", { name: "Discard" }) as HTMLButtonElement;
    expect(discard.disabled).toBe(true);
    fireEvent.click(write);
    fireEvent.click(discard);
    expect(server.posts()).toEqual([]);
  });

  it("turns off Remove skill, Discard lesson and Import already open once the acting coordinator turns too old, and a click sends nothing", async () => {
    let lower: () => void = () => {};
    function Shifting() {
      const [coordinator, setCoordinator] = useState(LESSONS_SINCE);
      useEffect(() => {
        lower = () => setCoordinator(SKILLS_SINCE - 1);
      }, []);
      const state = { ...emptyState, synced: true, settings: settings({ skills: { k1: skill("k1", "review"), k2: skill("k2", "lint") } }), protocol: 33, protocols: { [PEER]: coordinator } };
      return <SettingsSkills {...pageProps({ state, machines: [view("machine-1"), view(PEER, true)], here: "machine-1" })} />;
    }
    picker(dir("lib", { one: { "SKILL.md": skillText("one") } }));
    const server = lessonServer([held(1, "review", "- a"), held(2, "lint", "- b")]);
    await renderApp(<Shifting />);
    await screen.findByText(BAND("2 new lessons", "2 skills"));
    await add();
    expect(((await screen.findByRole("button", { name: /^Import/ })) as HTMLButtonElement).disabled).toBe(false);
    const review = rowOf("review");
    fireEvent.click(within(review).getByRole("button", { name: "Remove review" }));
    fireEvent.click(within(review).getByRole("button", { name: "Show lessons for review" }));
    fireEvent.click(within(within(review).getByRole("list", { name: "New lessons" })).getByRole("button", { name: "Discard" }));
    expect((within(review).getByRole("button", { name: "Remove skill" }) as HTMLButtonElement).disabled).toBe(false);
    expect((within(review).getByRole("button", { name: "Discard lesson" }) as HTMLButtonElement).disabled).toBe(false);

    act(() => lower());
    const removeSkill = within(review).getByRole("button", { name: "Remove skill" }) as HTMLButtonElement;
    const discardLesson = within(review).getByRole("button", { name: "Discard lesson" }) as HTMLButtonElement;
    const importIt = screen.getByRole("button", { name: /^Import/ }) as HTMLButtonElement;
    expect(removeSkill.disabled).toBe(true);
    expect(discardLesson.disabled).toBe(true);
    expect(importIt.disabled).toBe(true);
    fireEvent.click(removeSkill);
    fireEvent.click(discardLesson);
    fireEvent.click(importIt);
    expect(server.posts()).toEqual([]);
  });
});

describe("SettingsSkills intro", () => {
  it("says sessions get every skill kept here", async () => {
    await open();
    expect(
      screen.getByText(
        "Skills you add here are kept for the whole fleet, each named by its slash command. Each new session starts with every skill kept here. Add one skill folder, or a library folder holding several.",
      ),
    ).toBeDefined();
    expect(screen.queryByText(/do not get them/)).toBeNull();
  });
});
