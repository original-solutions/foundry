import { afterEach, describe, expect, it, vi } from "vitest";
import { addition, askOnce, canWrite, downloadText, isRefusedPicker, repick, writeLessons } from "./lessonWrite";

type Tree = { [name: string]: string | Tree };

interface World {
  permission: PermissionState;
  asked: { folder: string; mode: string | undefined }[];
  opened: number;
  failWrite?: Error;
  failClose?: Error;
}

const encoder = new TextEncoder();

function file(name: string, parent: Tree, world: World) {
  const bytes = () => encoder.encode(parent[name] as string);
  return {
    kind: "file" as const,
    name,
    getFile: async () => ({ size: bytes().length, text: async () => new TextDecoder().decode(bytes()) }),
    createWritable: async ({ keepExistingData = false }: { keepExistingData?: boolean } = {}) => {
      world.opened += 1;
      let buffer = keepExistingData ? bytes() : new Uint8Array();
      let at = 0;
      return {
        abort: async () => {},
        seek: async (position: number) => {
          at = position;
        },
        write: async (data: string) => {
          if (world.failWrite) throw world.failWrite;
          const chunk = encoder.encode(data);
          const next = new Uint8Array(Math.max(buffer.length, at + chunk.length));
          next.set(buffer);
          next.set(chunk, at);
          buffer = next;
          at += chunk.length;
        },
        close: async () => {
          if (world.failClose) throw world.failClose;
          parent[name] = new TextDecoder("utf-8", { ignoreBOM: true }).decode(buffer);
        },
      };
    },
  };
}

function folder(name: string, tree: Tree, world: World): FileSystemDirectoryHandle {
  const missing = (n: string) => new DOMException(`${n} was not found`, "NotFoundError");
  return {
    kind: "directory",
    name,
    tree,
    requestPermission: async ({ mode }: { mode?: string } = {}) => {
      world.asked.push({ folder: name, mode });
      return world.permission;
    },
    isSameEntry: async (other: { tree?: Tree }) => other.tree === tree,
    values: async function* () {
      for (const [n, v] of Object.entries(tree)) yield typeof v === "string" ? file(n, tree, world) : folder(n, v, world);
    },
    getDirectoryHandle: async (n: string, { create = false }: { create?: boolean } = {}) => {
      if (tree[n] === undefined && create) tree[n] = {};
      const v = tree[n];
      if (v === undefined) throw missing(n);
      if (typeof v === "string") throw new DOMException(`${n} is a file`, "TypeMismatchError");
      return folder(n, v, world);
    },
    getFileHandle: async (n: string, { create = false }: { create?: boolean } = {}) => {
      if (tree[n] === undefined && create) tree[n] = "";
      const v = tree[n];
      if (v === undefined) throw missing(n);
      if (typeof v !== "string") throw new DOMException(`${n} is a folder`, "TypeMismatchError");
      return file(n, tree, world);
    },
  } as unknown as FileSystemDirectoryHandle;
}

const world = (extra: Partial<World> = {}): World => ({ permission: "granted", asked: [], opened: 0, ...extra });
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
});

describe("downloadText", () => {
  it("holds the bytes Write to folder appends to a file that ends in a newline", () => {
    expect(downloadText([l("1", "- a"), l("2", "- b\n  more"), l("3", "- a")])).toBe("\n- a\n\n- b\n  more");
  });
});

describe("writeLessons", () => {
  it("asks for readwrite, appends the new lessons to the skill folder's file, and returns every id", async () => {
    const w = world();
    const tree: Tree = { "SKILL.md": "x", references: { "field-lessons.md": "# review field lessons\n- old\n" } };
    const ids = await writeLessons({ handle: folder("review", tree, w), path: "" }, "review", [l("1", "- old"), l("2", "- new")]);
    expect(ids).toEqual(["1", "2"]);
    expect(w.asked).toEqual([{ folder: "review", mode: "readwrite" }]);
    expect((tree.references as Tree)["field-lessons.md"]).toBe("# review field lessons\n- old\n\n- new");
  });

  it("creates references/ and the file with the stub title when missing", async () => {
    const tree: Tree = { "SKILL.md": "x" };
    await writeLessons({ handle: folder("review", tree, world()), path: "" }, "review", [l("1", "- new")]);
    expect((tree.references as Tree)["field-lessons.md"]).toBe("# review field lessons\n\n- new");
  });

  it("resolves a library handle's relative path", async () => {
    const w = world();
    const tree: Tree = { other: { "SKILL.md": "x" }, tools: { review: { "SKILL.md": "x", references: { "field-lessons.md": "# r\n" } } } };
    await writeLessons({ handle: folder("lib", tree, w), path: "tools/review" }, "review", [l("1", "- new")]);
    expect((((tree.tools as Tree).review as Tree).references as Tree)["field-lessons.md"]).toBe("# r\n\n- new");
    expect(w.asked).toEqual([{ folder: "lib", mode: "readwrite" }]);
  });

  it("throws on denied permission and writes nothing", async () => {
    const tree: Tree = { "SKILL.md": "x" };
    await expect(writeLessons({ handle: folder("review", tree, world({ permission: "denied" })), path: "" }, "review", [l("1", "- new")])).rejects.toThrow("This browser may not write to review.");
    expect(tree.references).toBeUndefined();
  });

  it("throws NotFoundError when a library's skill folder is gone", async () => {
    const error = await writeLessons({ handle: folder("lib", {}, world()), path: "review" }, "review", [l("1", "- new")]).catch((e: unknown) => e);
    expect((error as DOMException).name).toBe("NotFoundError");
  });

  it("gives an empty lessons file the stub title", async () => {
    const tree: Tree = { references: { "field-lessons.md": "" } };
    await writeLessons({ handle: folder("review", tree, world()), path: "" }, "review", [l("1", "- new")]);
    expect((tree.references as Tree)["field-lessons.md"]).toBe("# review field lessons\n\n- new");
  });

  it("keeps the file's own bytes and appends after them", async () => {
    const tree: Tree = { references: { "field-lessons.md": "\uFEFF# r\n- caf\u00e9\n" } };
    await writeLessons({ handle: folder("review", tree, world()), path: "" }, "review", [l("1", "- new")]);
    expect((tree.references as Tree)["field-lessons.md"]).toBe("\uFEFF# r\n- caf\u00e9\n\n- new");
  });

  it("appends with the file's CRLF line ends", async () => {
    const tree: Tree = { references: { "field-lessons.md": "# r\r\n- old\r\n" } };
    await writeLessons({ handle: folder("review", tree, world()), path: "" }, "review", [l("1", "- new\n  more"), l("2", "- next")]);
    expect((tree.references as Tree)["field-lessons.md"]).toBe("# r\r\n- old\r\n\r\n- new\r\n  more\r\n\r\n- next");
  });

  it("opens nothing for writing when every lesson is already in the file, and still returns every id", async () => {
    const w = world();
    const tree: Tree = { references: { "field-lessons.md": "# r\n- a\n- b\n" } };
    expect(await writeLessons({ handle: folder("review", tree, w), path: "" }, "review", [l("1", "- a"), l("2", "- b")])).toEqual(["1", "2"]);
    expect(w.opened).toBe(0);
    expect((tree.references as Tree)["field-lessons.md"]).toBe("# r\n- a\n- b\n");
  });

  it("passes the error of a failed close on", async () => {
    const tree: Tree = { references: { "field-lessons.md": "# r\n" } };
    await expect(writeLessons({ handle: folder("review", tree, world({ failClose: new DOMException("The disk is full.", "QuotaExceededError") })), path: "" }, "review", [l("1", "- new")])).rejects.toThrow("The disk is full.");
    expect((tree.references as Tree)["field-lessons.md"]).toBe("# r\n");
  });

  it("passes the error of a failed write on", async () => {
    const tree: Tree = { references: { "field-lessons.md": "# r\n" } };
    await expect(writeLessons({ handle: folder("review", tree, world({ failWrite: new Error("disk full") })), path: "" }, "review", [l("1", "- new")])).rejects.toThrow("disk full");
    expect((tree.references as Tree)["field-lessons.md"]).toBe("# r\n");
  });
});

describe("askOnce", () => {
  it("asks once for two handles of one folder, and again for another folder", async () => {
    const w = world();
    const lib: Tree = { a: {}, b: {} };
    const ask = askOnce();
    await ask(folder("lib", lib, w));
    await ask(folder("lib", lib, w));
    await ask(folder("solo", {}, w));
    expect(w.asked.map((a) => a.folder)).toEqual(["lib", "solo"]);
  });

  it("refuses again, without asking again, a folder that was denied", async () => {
    const w = world({ permission: "denied" });
    const lib: Tree = {};
    const ask = askOnce();
    await expect(ask(folder("lib", lib, w))).rejects.toThrow("This browser may not write to lib.");
    await expect(ask(folder("lib", lib, w))).rejects.toThrow("This browser may not write to lib.");
    expect(w.asked).toHaveLength(1);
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
    const handle = folder("review", { "SKILL.md": "x" }, world());
    const show = pickerOf(handle);
    expect(await repick("review")).toEqual({ handle, path: "" });
    expect(show).toHaveBeenCalledWith({ mode: "readwrite" });
  });

  it("uses a folder with <name>/SKILL.md as a library folder", async () => {
    const handle = folder("lib", { review: { "SKILL.md": "x" } }, world());
    pickerOf(handle);
    expect(await repick("review")).toEqual({ handle, path: "review" });
  });

  it("refuses any other folder", async () => {
    pickerOf(folder("lib", { review: { "notes.md": "x" }, "SKILL.md": {} }, world()));
    await expect(repick("review")).rejects.toThrow("That folder has neither SKILL.md nor review/SKILL.md.");
  });

  it("answers nothing for a cancelled picker", async () => {
    pickerOf(new DOMException("cancelled", "AbortError"));
    expect(await repick("review")).toBeUndefined();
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
