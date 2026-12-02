import { afterEach, describe, expect, it, vi } from "vitest";
import { addition, askOnce, canWrite, downloadText, isRefusedPicker, repick, writeEvery, writeLessons, writeSkill } from "./lessonWrite";
import { get } from "./skillHandles";
import { drive, folder, type FolderTree } from "./test-fixtures";

vi.mock("./skillHandles", () => ({ get: vi.fn(async () => undefined) }));

const l = (id: string, text: string) => ({ id, text });

afterEach(() => vi.unstubAllGlobals());

describe("addition", () => {
  it("puts one blank line before each lesson after a file that ends in a newline", () => {
    expect(addition("# x field lessons\n- old\n", [l("1", "- a"), l("2", "- b")])).toEqual({ suffix: "\n- a\n\n- b", ids: ["1", "2"] });
  });

  it("ends a file without a trailing newline before the blank line", () => {
    expect(addition("# x field lessons", [l("1", "- a")]).suffix).toBe("\n\n- a");
  });

  it("skips a lesson whose text the file holds, and still names its id", () => {
    expect(addition("# x\n- a\n  more\n", [l("1", "- a\n  more"), l("2", "- b")])).toEqual({ suffix: "\n- b", ids: ["1", "2"] });
  });

  it("finds a lesson in a file with CRLF line ends", () => {
    expect(addition("# x\r\n- a\r\n  more\r\n", [l("1", "- a\n  more")])).toEqual({ suffix: "", ids: ["1"] });
  });

  it("writes two lessons with one text once", () => {
    expect(addition("# x\n", [l("1", "- a"), l("2", "- a")])).toEqual({ suffix: "\n- a", ids: ["1", "2"] });
  });

  it("appends a lesson whose text is only the start of a longer entry", () => {
    expect(addition("# x field lessons\n- use pnpm workspaces for installs\n", [l("1", "- use pnpm")])).toEqual({ suffix: "\n- use pnpm", ids: ["1"] });
  });

  it("appends a lesson whose text sits inside another entry or the title", () => {
    expect(addition("# x field lessons\n- a\n  - nested\n", [l("1", "- nested"), l("2", "field lessons")])).toEqual({ suffix: "\n- nested\n\nfield lessons", ids: ["1", "2"] });
  });

  it("skips a lesson equal to an entry split before each column-0 '- ', '* ', '#' or numbered line, trimmed of blank lines", () => {
    const file = "\n\nintro\n# x\n1. first\n   detail\n\n2. second\n\n\n* star\n- dash\n## later\n\n";
    const lessons = [l("1", "1. first\n   detail"), l("2", "2. second"), l("3", "* star"), l("4", "- dash"), l("5", "# x"), l("6", "intro"), l("7", "## later"), l("8", "1. first")];
    expect(addition(file, lessons)).toEqual({ suffix: "\n1. first", ids: ["1", "2", "3", "4", "5", "6", "7", "8"] });
  });

  it("appends a lesson after a longer one it is the start of in the same write", () => {
    expect(addition("# x\n", [l("1", "- a b"), l("2", "- a")])).toEqual({ suffix: "\n- a b\n\n- a", ids: ["1", "2"] });
  });

  it("skips a lesson that stands as a whole block between blank lines in the middle of the file, though it starts with no marker", () => {
    expect(addition("# x\n- a\n\n  also pin node 20\n\n- b\n", [l("1", "  also pin node 20")])).toEqual({ suffix: "", ids: ["1"] });
    expect(addition("  also pin node 20\n\n  then npm 10\n- b\n", [l("1", "  also pin node 20")])).toEqual({ suffix: "", ids: ["1"] });
    expect(addition("# x\n- a\n\n  also pin node 20\n\n\n", [l("1", "  also pin node 20")])).toEqual({ suffix: "", ids: ["1"] });
  });

  it("skips a lesson with no marker that stands as a whole block in a file with CRLF line ends", () => {
    expect(addition("# r\r\n- a\r\n\r\n  also pin node 20\r\n", [l("1", "  also pin node 20")])).toEqual({ suffix: "", ids: ["1"] });
  });

  it("reads a line of only spaces or tabs as a blank line around a block", () => {
    expect(addition("# x\n- a\n  \n  also pin node 20\n", [l("1", "  also pin node 20")])).toEqual({ suffix: "", ids: ["1"] });
    expect(addition("# x\n- a\n\n  also pin node 20\n\t\n- b\n", [l("1", "  also pin node 20")])).toEqual({ suffix: "", ids: ["1"] });
  });

  it("appends a lesson with no marker whose text is only part of a longer block", () => {
    expect(addition("# x\n- a\n\n  also pin node 20 and npm 10\n", [l("1", "  also pin node 20")])).toEqual({ suffix: "\n  also pin node 20", ids: ["1"] });
    expect(addition("# x\n- a\n  also pin node 20\n", [l("1", "  also pin node 20")])).toEqual({ suffix: "\n  also pin node 20", ids: ["1"] });
    expect(addition("# x\n- a\n\n  also pin node 20\n  then npm 10\n", [l("1", "  also pin node 20")])).toEqual({ suffix: "\n  also pin node 20", ids: ["1"] });
    expect(addition("# x\n- a\n\nalso pin node 20\n", [l("1", "  also pin node 20")])).toEqual({ suffix: "\n  also pin node 20", ids: ["1"] });
  });

  it("appends a lesson that is only part of an entry in a file with CRLF line ends", () => {
    expect(addition("# x\r\n- use pnpm workspaces\r\n- b\r\n", [l("1", "- b"), l("2", "- use pnpm")])).toEqual({ suffix: "\n- use pnpm", ids: ["1", "2"] });
  });
});

describe("downloadText", () => {
  it("holds the bytes Write to folder appends to a file that ends in a newline", () => {
    expect(downloadText([l("1", "- a"), l("2", "- b\n  more"), l("3", "- a")])).toBe("\n- a\n\n- b\n  more");
  });
});

describe("writeLessons", () => {
  it("asks for readwrite, appends the new lessons to the skill folder's file, and returns every id", async () => {
    const w = drive();
    const tree: FolderTree = { "SKILL.md": "x", references: { "field-lessons.md": "# review field lessons\n- old\n" } };
    const ids = await writeLessons({ handle: folder("review", tree, w), path: "" }, "review", [l("1", "- old"), l("2", "- new")]);
    expect(ids).toEqual(["1", "2"]);
    expect(w.asked).toEqual([{ folder: "review", mode: "readwrite" }]);
    expect((tree.references as FolderTree)["field-lessons.md"]).toBe("# review field lessons\n- old\n\n- new");
  });

  it("creates references/ and the file with the stub title when missing", async () => {
    const tree: FolderTree = { "SKILL.md": "x" };
    await writeLessons({ handle: folder("review", tree, drive()), path: "" }, "review", [l("1", "- new")]);
    expect((tree.references as FolderTree)["field-lessons.md"]).toBe("# review field lessons\n\n- new");
  });

  it("resolves a library handle's relative path", async () => {
    const w = drive();
    const tree: FolderTree = { other: { "SKILL.md": "x" }, tools: { review: { "SKILL.md": "x", references: { "field-lessons.md": "# r\n" } } } };
    await writeLessons({ handle: folder("lib", tree, w), path: "tools/review" }, "review", [l("1", "- new")]);
    expect((((tree.tools as FolderTree).review as FolderTree).references as FolderTree)["field-lessons.md"]).toBe("# r\n\n- new");
    expect(w.asked).toEqual([{ folder: "lib", mode: "readwrite" }]);
  });

  it("throws on denied permission and writes nothing", async () => {
    const tree: FolderTree = { "SKILL.md": "x" };
    await expect(writeLessons({ handle: folder("review", tree, drive({ permission: "denied" })), path: "" }, "review", [l("1", "- new")])).rejects.toThrow("This browser may not write to review.");
    expect(tree.references).toBeUndefined();
  });

  it("throws NotFoundError when a library's skill folder is gone", async () => {
    const error = await writeLessons({ handle: folder("lib", {}, drive()), path: "review" }, "review", [l("1", "- new")]).catch((e: unknown) => e);
    expect((error as DOMException).name).toBe("NotFoundError");
  });

  it("gives an empty lessons file the stub title", async () => {
    const tree: FolderTree = { references: { "field-lessons.md": "" } };
    await writeLessons({ handle: folder("review", tree, drive()), path: "" }, "review", [l("1", "- new")]);
    expect((tree.references as FolderTree)["field-lessons.md"]).toBe("# review field lessons\n\n- new");
  });

  it("keeps the file's own bytes and appends after them", async () => {
    const tree: FolderTree = { references: { "field-lessons.md": "\uFEFF# r\n- caf\u00e9\n" } };
    await writeLessons({ handle: folder("review", tree, drive()), path: "" }, "review", [l("1", "- new")]);
    expect((tree.references as FolderTree)["field-lessons.md"]).toBe("\uFEFF# r\n- caf\u00e9\n\n- new");
  });

  it("appends with the file's CRLF line ends", async () => {
    const tree: FolderTree = { references: { "field-lessons.md": "# r\r\n- old\r\n" } };
    await writeLessons({ handle: folder("review", tree, drive()), path: "" }, "review", [l("1", "- new\n  more"), l("2", "- next")]);
    expect((tree.references as FolderTree)["field-lessons.md"]).toBe("# r\r\n- old\r\n\r\n- new\r\n  more\r\n\r\n- next");
  });

  it("opens nothing for writing when every lesson is already in the file, and still returns every id", async () => {
    const w = drive();
    const tree: FolderTree = { references: { "field-lessons.md": "# r\n- a\n- b\n" } };
    expect(await writeLessons({ handle: folder("review", tree, w), path: "" }, "review", [l("1", "- a"), l("2", "- b")])).toEqual(["1", "2"]);
    expect(w.opened).toBe(0);
    expect((tree.references as FolderTree)["field-lessons.md"]).toBe("# r\n- a\n- b\n");
  });

  it("passes the error of a failed close on", async () => {
    const tree: FolderTree = { references: { "field-lessons.md": "# r\n" } };
    await expect(writeLessons({ handle: folder("review", tree, drive({ failClose: new DOMException("The disk is full.", "QuotaExceededError") })), path: "" }, "review", [l("1", "- new")])).rejects.toThrow("The disk is full.");
    expect((tree.references as FolderTree)["field-lessons.md"]).toBe("# r\n");
  });

  it("passes the error of a failed write on", async () => {
    const tree: FolderTree = { references: { "field-lessons.md": "# r\n" } };
    await expect(writeLessons({ handle: folder("review", tree, drive({ failWrite: new Error("disk full") })), path: "" }, "review", [l("1", "- new")])).rejects.toThrow("disk full");
    expect((tree.references as FolderTree)["field-lessons.md"]).toBe("# r\n");
  });
});

describe("askOnce", () => {
  it("asks once for two handles of one folder, and again for another folder", async () => {
    const w = drive();
    const lib: FolderTree = { a: {}, b: {} };
    const ask = askOnce();
    await ask(folder("lib", lib, w));
    await ask(folder("lib", lib, w));
    await ask(folder("solo", {}, w));
    expect(w.asked.map((a) => a.folder)).toEqual(["lib", "solo"]);
  });

  it("refuses again, without asking again, a folder that was denied", async () => {
    const w = drive({ permission: "denied" });
    const lib: FolderTree = {};
    const ask = askOnce();
    await expect(ask(folder("lib", lib, w))).rejects.toThrow("This browser may not write to lib.");
    await expect(ask(folder("lib", lib, w))).rejects.toThrow("This browser may not write to lib.");
    expect(w.asked).toHaveLength(1);
  });
});

describe("writeLessons in two tabs", () => {
  function lockManager() {
    const tails = new Map<string, Promise<unknown>>();
    const names: string[] = [];
    const request = async <T>(name: string, work: () => Promise<T>) => {
      names.push(name);
      const before = tails.get(name) ?? Promise.resolve();
      const run = before.then(work, work);
      tails.set(name, run.catch(() => {}));
      return run;
    };
    vi.stubGlobal("navigator", { ...navigator, locks: { request } });
    return names;
  }

  it("takes turns on one skill's file, so a stale tab's append does not overwrite the other's", async () => {
    const names = lockManager();
    let close!: () => void;
    const tree: FolderTree = { "SKILL.md": "x", references: { "field-lessons.md": "# review field lessons\n" } };
    const w = drive({ closing: new Promise<void>((resolve) => (close = resolve)) });
    const entry = { handle: folder("review", tree, w), path: "" };
    const first = writeLessons(entry, "review", [l("1", "- x"), l("2", "- y")]);
    const second = writeLessons(entry, "review", [l("1", "- x")]);
    await new Promise((resolve) => setTimeout(resolve, 20));
    close();
    expect(await first).toEqual(["1", "2"]);
    expect(await second).toEqual(["1"]);
    expect((tree.references as FolderTree)["field-lessons.md"]).toBe("# review field lessons\n\n- x\n\n- y");
    expect(w.opened).toBe(1);
    expect(names).toEqual(["foundry-lessons:review", "foundry-lessons:review"]);
  });

  it("writes a lesson with no marker once when a stale tab writes it again under the lock", async () => {
    lockManager();
    let close!: () => void;
    const tree: FolderTree = { "SKILL.md": "x", references: { "field-lessons.md": "# review field lessons\n- a\n" } };
    const w = drive({ closing: new Promise<void>((resolve) => (close = resolve)) });
    const entry = { handle: folder("review", tree, w), path: "" };
    const first = writeLessons(entry, "review", [l("1", "  also pin node 20")]);
    const second = writeLessons(entry, "review", [l("1", "  also pin node 20")]);
    await new Promise((resolve) => setTimeout(resolve, 20));
    close();
    expect([await first, await second]).toEqual([["1"], ["1"]]);
    expect((tree.references as FolderTree)["field-lessons.md"]).toBe("# review field lessons\n- a\n\n  also pin node 20");
    expect(w.opened).toBe(1);
  });

  it("does not append a lesson with no marker again when the write to a CRLF file is retried", async () => {
    const w = drive();
    const tree: FolderTree = { "SKILL.md": "x", references: { "field-lessons.md": "# r\r\n- a\r\n" } };
    const entry = { handle: folder("review", tree, w), path: "" };
    expect(await writeLessons(entry, "review", [l("1", "  also pin node 20")])).toEqual(["1"]);
    expect(await writeLessons(entry, "review", [l("1", "  also pin node 20")])).toEqual(["1"]);
    expect((tree.references as FolderTree)["field-lessons.md"]).toBe("# r\r\n- a\r\n\r\n  also pin node 20");
    expect(w.opened).toBe(1);
  });

  it("writes where the browser has no Web Locks", async () => {
    const tree: FolderTree = { "SKILL.md": "x" };
    expect("locks" in navigator).toBe(false);
    expect(await writeLessons({ handle: folder("review", tree, drive()), path: "" }, "review", [l("1", "- a")])).toEqual(["1"]);
    expect((tree.references as FolderTree)["field-lessons.md"]).toBe("# review field lessons\n\n- a");
  });
});

describe("repick", () => {
  const pickerOf = (picked: FileSystemDirectoryHandle | DOMException) => {
    const show = vi.fn(async (options?: { mode?: string }) => {
      void options;
      if (picked instanceof DOMException) throw picked;
      return picked;
    });
    vi.stubGlobal("showDirectoryPicker", show);
    return show;
  };

  it("uses a folder with SKILL.md as the skill folder, picked for readwrite", async () => {
    const handle = folder("review", { "SKILL.md": "x" }, drive());
    const show = pickerOf(handle);
    expect(await repick("review")).toEqual({ handle, path: "" });
    expect(show).toHaveBeenCalledWith({ mode: "readwrite" });
  });

  it("uses a folder whose SKILL.md frontmatter names the skill, whatever the folder is called", async () => {
    const handle = folder("review-v2", { "SKILL.md": "---\nname: 'review'\ndescription: d\n---\n" }, drive());
    pickerOf(handle);
    expect(await repick("review")).toEqual({ handle, path: "" });
  });

  it("refuses a folder whose SKILL.md frontmatter names another skill, though the folder has the skill's name", async () => {
    pickerOf(folder("review", { "SKILL.md": "---\nname: lint\n---\n" }, drive()));
    await expect(repick("review")).rejects.toThrow("That folder holds the skill lint, not review.");
  });

  it("matches by the folder's name when its SKILL.md has no frontmatter name", async () => {
    const handle = folder("review", { "SKILL.md": "---\ndescription: d\n---\n" }, drive());
    pickerOf(handle);
    expect(await repick("review")).toEqual({ handle, path: "" });
    pickerOf(folder("lint", { "SKILL.md": "no frontmatter" }, drive()));
    await expect(repick("review")).rejects.toThrow("That folder's SKILL.md gives no skill name this page can read, and the folder is not named review.");
  });

  it("matches by the folder's name when its SKILL.md frontmatter name is not one the daemon accepts", async () => {
    const handle = folder("review", { "SKILL.md": "---\nname: review # code reviewer\n---\n" }, drive());
    pickerOf(handle);
    expect(await repick("review")).toEqual({ handle, path: "" });
    pickerOf(folder("code-review", { "SKILL.md": "---\nname: >-\n  review\n---\n" }, drive()));
    await expect(repick("review")).rejects.toThrow("That folder's SKILL.md gives no skill name this page can read, and the folder is not named review.");
  });

  it("matches by the folder's name when its SKILL.md is there but cannot be read", async () => {
    const unreadable = { kind: "file", name: "SKILL.md", getFile: async () => Promise.reject(new DOMException("locked", "NotReadableError")) };
    const handle = { ...folder("review", { "SKILL.md": "x" }, drive()), getFileHandle: async () => unreadable } as unknown as FileSystemDirectoryHandle;
    pickerOf(handle);
    expect(await repick("review")).toEqual({ handle, path: "" });
  });

  it("uses a library folder whose own SKILL.md names another skill when it holds <name>/SKILL.md", async () => {
    const handle = folder("lib", { "SKILL.md": "---\nname: tools\n---\n", review: { "SKILL.md": "x" } }, drive());
    pickerOf(handle);
    expect(await repick("review")).toEqual({ handle, path: "review" });
  });

  it("refuses a folder named like the skill that has no SKILL.md, and writes and exports nothing", async () => {
    const sent = exports();
    const tree: FolderTree = { "notes.md": "x" };
    pickerOf(folder("review", tree, drive()));
    await expect(writeSkill("review", [l("1", "- a")])).rejects.toThrow("That folder has neither SKILL.md nor review/SKILL.md.");
    expect(tree).toEqual({ "notes.md": "x" });
    expect(sent).toEqual([]);
  });

  it("uses a folder with <name>/SKILL.md as a library folder", async () => {
    const handle = folder("lib", { review: { "SKILL.md": "x" } }, drive());
    pickerOf(handle);
    expect(await repick("review")).toEqual({ handle, path: "review" });
  });

  it("uses a library folder whose <name>/SKILL.md frontmatter names the skill", async () => {
    const handle = folder("lib", { review: { "SKILL.md": "---\nname: review\n---\n" } }, drive());
    pickerOf(handle);
    expect(await repick("review")).toEqual({ handle, path: "review" });
  });

  it("refuses a library folder whose <name>/SKILL.md frontmatter names another skill", async () => {
    pickerOf(folder("lib", { review: { "SKILL.md": "---\nname: lint\n---\n" } }, drive()));
    await expect(repick("review")).rejects.toThrow("That folder's review/SKILL.md holds the skill lint, not review.");
  });

  it("refuses any other folder", async () => {
    pickerOf(folder("lib", { review: { "notes.md": "x" }, "SKILL.md": {} }, drive()));
    await expect(repick("review")).rejects.toThrow("That folder has neither SKILL.md nor review/SKILL.md.");
  });

  it("answers nothing for a cancelled picker", async () => {
    pickerOf(new DOMException("cancelled", "AbortError"));
    expect(await repick("review")).toBeUndefined();
  });
});

function exports() {
  const sent: string[][] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit = {}) => {
      if (url !== "/api/lessons/exported") throw new Error(`unexpected request ${url}`);
      sent.push((JSON.parse(String(init.body)) as { ids: string[] }).ids);
      return new Response(null, { status: 204 });
    }),
  );
  return sent;
}

function stored(entries: Record<string, { handle: FileSystemDirectoryHandle; path: string }>) {
  vi.mocked(get).mockImplementation(async (name: string) => entries[name]);
}

describe("writeSkill", () => {
  afterEach(() => vi.mocked(get).mockImplementation(async () => undefined));

  it("writes through the stored handle and exports after the close", async () => {
    const sent = exports();
    const tree: FolderTree = { "SKILL.md": "x" };
    stored({ review: { handle: folder("review", tree, drive()), path: "" } });
    expect(await writeSkill("review", [l("1", "- a")])).toEqual({ kind: "wrote", count: 1 });
    expect((tree.references as FolderTree)["field-lessons.md"]).toBe("# review field lessons\n\n- a");
    expect(sent).toEqual([["1"]]);
  });

  it("opens the picker when the stored folder is gone, and says so when the picker is cancelled or refused", async () => {
    const sent = exports();
    stored({ review: { handle: folder("lib", {}, drive()), path: "review" } });
    vi.stubGlobal("showDirectoryPicker", async () => {
      throw new DOMException("cancelled", "AbortError");
    });
    expect(await writeSkill("review", [l("1", "- a")])).toEqual({ kind: "cancelled" });
    vi.stubGlobal("showDirectoryPicker", async () => {
      throw new DOMException("no click", "SecurityError");
    });
    expect(await writeSkill("review", [l("1", "- a")])).toEqual({ kind: "picker refused" });
    expect(sent).toEqual([]);
  });

  it("writes nothing and exports nothing when the picked folder holds another skill", async () => {
    const sent = exports();
    const tree: FolderTree = { "SKILL.md": "---\nname: lint\n---\n" };
    vi.stubGlobal("showDirectoryPicker", async () => folder("lint", tree, drive()));
    await expect(writeSkill("review", [l("1", "- a")])).rejects.toThrow("That folder holds the skill lint, not review.");
    expect(tree).toEqual({ "SKILL.md": "---\nname: lint\n---\n" });
    expect(sent).toEqual([]);
  });

  it("writes nothing and exports nothing when the picked library's <name>/SKILL.md holds another skill", async () => {
    const sent = exports();
    const tree: FolderTree = { review: { "SKILL.md": "---\nname: lint\n---\n" } };
    vi.stubGlobal("showDirectoryPicker", async () => folder("lib", tree, drive()));
    await expect(writeSkill("review", [l("1", "- a")])).rejects.toThrow("That folder's review/SKILL.md holds the skill lint, not review.");
    expect(tree).toEqual({ review: { "SKILL.md": "---\nname: lint\n---\n" } });
    expect(sent).toEqual([]);
  });

  it("writes to the picked folder and exports when it is the skill's folder", async () => {
    const sent = exports();
    const tree: FolderTree = { "SKILL.md": "---\nname: review\n---\n" };
    vi.stubGlobal("showDirectoryPicker", async () => folder("skill", tree, drive()));
    expect(await writeSkill("review", [l("1", "- a")])).toEqual({ kind: "wrote", count: 1 });
    expect((tree.references as FolderTree)["field-lessons.md"]).toBe("# review field lessons\n\n- a");
    expect(sent).toEqual([["1"]]);
  });
});

describe("writeEvery", () => {
  afterEach(() => vi.mocked(get).mockImplementation(async () => undefined));

  it("writes each reachable skill, counts the rest as missed, and reports each outcome in order", async () => {
    const sent = exports();
    const failure = new Error("The disk is full.");
    stored({ review: { handle: folder("review", { "SKILL.md": "x" }, drive()), path: "" }, lint: { handle: folder("lint", { "SKILL.md": "x" }, drive({ failClose: failure })), path: "" } });
    const seen: [string, unknown][] = [];
    const report = await writeEvery(
      [
        { name: "review", lessons: [l("1", "- a"), l("2", "- b")] },
        { name: "lint", lessons: [l("3", "- c")] },
        { name: "docs", lessons: [l("4", "- d")] },
      ],
      (name, outcome) => seen.push([name, outcome]),
    );
    expect(report).toEqual({ lessons: 2, written: 1, missed: 2 });
    expect(seen).toEqual([
      ["review", { kind: "wrote", count: 2 }],
      ["lint", { kind: "failed", error: failure }],
      ["docs", { kind: "missed" }],
    ]);
    expect(sent).toEqual([["1", "2"]]);
  });
});

describe("isRefusedPicker", () => {
  it("is true for a picker refused for want of a click, and false for a cancel", () => {
    expect(isRefusedPicker(new DOMException("x", "SecurityError"))).toBe(true);
    expect(isRefusedPicker(new DOMException("x", "NotAllowedError"))).toBe(true);
    expect(isRefusedPicker(new DOMException("x", "AbortError"))).toBe(false);
    expect(isRefusedPicker(new Error("x"))).toBe(false);
  });
});

describe("canWrite", () => {
  it("is true only where showDirectoryPicker exists", () => {
    expect(canWrite()).toBe(false);
    vi.stubGlobal("showDirectoryPicker", () => undefined);
    expect(canWrite()).toBe(true);
  });
});
