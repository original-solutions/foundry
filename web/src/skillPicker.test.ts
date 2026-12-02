import { describe, expect, it } from "vitest";
import { SKILL_MAX_BYTES, SKILL_MAX_FILES } from "./generated/limits";
import type { Skill } from "./api";
import { IGNORED, bundle, frontmatterName, inspect, pathRefusal, pick, review, tar, walk, type Candidate } from "./skillPicker";

const UNREADABLE = "unreadable-file";

type Tree = { [name: string]: string | number | Tree };

function file(name: string, content: string | number) {
  const bytes = typeof content === "string" ? new TextEncoder().encode(content) : new Uint8Array(content);
  return {
    kind: "file" as const,
    name,
    getFile: async () => ({ size: bytes.length, text: async () => (content === UNREADABLE ? Promise.reject(new Error("unreadable")) : new TextDecoder().decode(bytes)), arrayBuffer: async () => bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength) }),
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

const skillText = (name: string) => `---\nname: ${name}\ndescription: Does ${name}\n---\nBody\n`;

describe("IGNORED", () => {
  it("names the five entries the walk skips", () => {
    expect(IGNORED).toEqual([".git", "node_modules", ".venv", "__pycache__", ".DS_Store"]);
  });
});

describe("pick", () => {
  it("takes a folder holding SKILL.md as one skill with an empty path", async () => {
    const root = dir("review", { "SKILL.md": skillText("review"), notes: { "a.md": "x" } });
    const found = await pick(root);
    expect(found).toHaveLength(1);
    expect(found[0]).toMatchObject({ folder: "review", path: "" });
    expect(found[0]!.dir).toBe(root);
  });

  it("takes each child folder holding SKILL.md as a skill of a library, and ignores the rest", async () => {
    const root = dir("library", { alpha: { "SKILL.md": "a" }, beta: { "SKILL.md": "b" }, gamma: { "README.md": "g" }, "SKILL.md.txt": "t", loose: "file" });
    const found = await pick(root);
    expect(found.map((f) => [f.folder, f.path])).toEqual([
      ["alpha", "alpha"],
      ["beta", "beta"],
    ]);
  });

  it("finds nothing when neither the folder nor a child holds SKILL.md", async () => {
    expect(await pick(dir("empty", { docs: { "a.md": "x" }, "readme.md": "x" }))).toEqual([]);
  });

  it("skips ignored folders of a library even when they hold SKILL.md", async () => {
    const root = dir("lib", { alpha: { "SKILL.md": "a" }, node_modules: { "SKILL.md": "x" }, ".git": { "SKILL.md": "x" }, ".venv": { "SKILL.md": "x" }, __pycache__: { "SKILL.md": "x" } });
    expect((await pick(root)).map((f) => f.folder)).toEqual(["alpha"]);
  });

  it("does not take a SKILL.md folder as the skill file", async () => {
    expect(await pick(dir("odd", { "SKILL.md": { inner: "x" } }))).toEqual([]);
  });
});

describe("walk", () => {
  it("lists every file with a slash path relative to the skill, skipping the ignore list at any depth", async () => {
    const root = dir("skill", {
      "SKILL.md": "s",
      ".git": { HEAD: "x" },
      node_modules: { pkg: { "index.js": "x" } },
      ".venv": { bin: "x" },
      __pycache__: { "a.pyc": "x" },
      ".DS_Store": "x",
      scripts: { "run.sh": "#!/bin/sh", __pycache__: { "b.pyc": "x" }, ".DS_Store": "x", deep: { node_modules: { z: "x" }, "keep.txt": "k" } },
      references: { "a.md": "aa" },
    });
    const files = await walk(root);
    expect(files.map((f) => f.path).sort()).toEqual(["SKILL.md", "references/a.md", "scripts/deep/keep.txt", "scripts/run.sh"]);
    expect(files.find((f) => f.path === "references/a.md")!.size).toBe(2);
  });

  it("stops once it has seen one file more than the cap, opening no more", async () => {
    let opened = 0;
    const entry = (name: string) => ({ kind: "file" as const, name, getFile: async () => (opened++, { size: 1 }) });
    const many = (name: string, n: number) => ({
      kind: "directory" as const,
      name,
      values: async function* () {
        for (let i = 0; i < n; i++) yield entry(`f${i}`);
      },
    });
    const root = {
      kind: "directory",
      name: "big",
      values: async function* () {
        yield entry("SKILL.md");
        yield many("a", SKILL_MAX_FILES);
        yield many("b", SKILL_MAX_FILES);
      },
    } as unknown as FileSystemDirectoryHandle;
    const files = await walk(root);
    expect(files).toHaveLength(SKILL_MAX_FILES + 1);
    expect(opened).toBe(SKILL_MAX_FILES + 1);
    expect(files.some((f) => f.path.startsWith("b/"))).toBe(false);
  });
});

describe("frontmatterName", () => {
  it("reads the first name line between the first --- line and the next", () => {
    expect(frontmatterName("---\nname: review\ndescription: x\n---\nname: other\n")).toBe("review");
  });

  it("removes surrounding single or double quotes and trims", () => {
    expect(frontmatterName('---\nname: "review"\n---\n')).toBe("review");
    expect(frontmatterName("---\nname:   'review'  \n---\n")).toBe("review");
  });

  it("reads through CRLF line ends", () => {
    expect(frontmatterName("---\r\nname: review\r\n---\r\n")).toBe("review");
  });

  it("cannot read one when there is no frontmatter, it is not closed, or the name is missing or empty", () => {
    expect(frontmatterName("name: review\n")).toBeUndefined();
    expect(frontmatterName("---\nname: review\n")).toBeUndefined();
    expect(frontmatterName("---\ndescription: x\n---\nname: review\n")).toBeUndefined();
    expect(frontmatterName("---\nname:\n---\n")).toBeUndefined();
    expect(frontmatterName('---\nname: ""\n---\n')).toBeUndefined();
    expect(frontmatterName("\n---\nname: review\n---\n")).toBeUndefined();
  });
});

describe("pathRefusal", () => {
  const ok = (path: string, all: string[] = [path]) => pathRefusal(path, all);

  it("refuses a path with a NUL byte, naming it", () => {
    expect(ok("a\0b")).toContain("NUL");
  });

  it("refuses a path holding a lone surrogate, which cannot be written as UTF-8, and accepts a paired one", () => {
    expect(ok("a\uD800b.md")).toContain("UTF-8");
    expect(ok("dir/\uDC00")).toContain("UTF-8");
    expect(ok("a😀.md")).toBeUndefined();
  });

  it("accepts a plain relative path", () => {
    expect(ok("a/b/c.md")).toBeUndefined();
  });

  it("refuses an absolute path, an empty part, a dot part and a dotdot part, naming the path", () => {
    for (const path of ["/a", "a//b", "a/./b", "../a", "a/../b", "a/"]) expect(ok(path)).toContain(path);
  });

  it("measures the ustar name in UTF-8 bytes: 100 fits, 101 does not", () => {
    expect(ok("a".repeat(100))).toBeUndefined();
    expect(ok("a".repeat(101))).toContain("a".repeat(101));
    expect(ok("é".repeat(50))).toBeUndefined();
    expect(ok("é".repeat(51))).toBeDefined();
  });

  it("accepts a long path that splits at one slash into a prefix of at most 155 and a name of at most 100", () => {
    expect(ok(`${"d".repeat(155)}/${"f".repeat(100)}`)).toBeUndefined();
    expect(ok(`${"d".repeat(156)}/${"f".repeat(100)}`)).toBeDefined();
    expect(ok(`${"d".repeat(155)}/${"f".repeat(101)}`)).toBeDefined();
    expect(ok(`${"d".repeat(60)}/${"e".repeat(60)}/${"f".repeat(60)}`)).toBeUndefined();
    expect(ok(`${"d".repeat(100)}/${"e".repeat(100)}/${"f".repeat(50)}`)).toBeDefined();
  });

  it("refuses two files with the same path, compared case-folded", () => {
    expect(pathRefusal("a/B.md", ["a/B.md", "a/b.md"])).toContain("a/B.md");
    expect(pathRefusal("a.md", ["a.md", "a.md"])).toContain("a.md");
  });

  it("refuses a file whose path is a folder of another, compared case-folded", () => {
    expect(pathRefusal("a", ["a", "a/b"])).toContain("a");
    expect(pathRefusal("A", ["A", "a/b"])).toBeDefined();
    expect(pathRefusal("a/b", ["a", "a/b"])).toBeDefined();
  });

  it.each([
    ["\u00e9.md in NFC beside e\u0301.md in NFD", "\u00e9.md", "e\u0301.md"],
    ["\u017fKILL.md beside SKILL.md", "\u017fKILL.md", "SKILL.md"],
    ["\u00df.md beside ss.md", "\u00df.md", "ss.md"],
    ["\u1e9e.md beside \u00df.md", "\u1e9e.md", "\u00df.md"],
    ["\u1e9e.md beside ss.md", "\u1e9e.md", "ss.md"],
    ["a with U+0301 then U+0323 beside a with U+0323 then U+0301", "a\u0301\u0323", "a\u0323\u0301"],
    ["SKILL.md beside skill.md", "SKILL.md", "skill.md"],
    ["stra\u00dfe.md beside STRASSE.md", "stra\u00dfe.md", "STRASSE.md"],
    ["\u03a3.md beside \u03c2.md", "\u03a3.md", "\u03c2.md"],
    ["\u00c9.md in NFC beside e\u0301.md in NFD", "\u00c9.md", "e\u0301.md"],
    ["docs/\u00c5ngstr\u00f6m.md in NFC beside the same name in NFD", "docs/\u00c5ngstr\u00f6m.md", "docs/A\u030angstro\u0308m.md"],
    ["\u00e1 with U+0323 beside \u1ea1 with U+0301", "\u00e1\u0323.md", "\u1ea1\u0301.md"],
    ["\u03aa\u0301.md beside \u0390.md", "\u03aa\u0301.md", "\u0390.md"],
    ["\u1fb4.md beside \u03b1 with U+0345 then U+0301", "\u1fb4.md", "\u03b1\u0345\u0301.md"],
    ["\u1f80 with U+0323 beside \u1f00 with U+0323 then \u03b9", "\u1f80\u0323.md", "\u1f00\u0323\u03b9.md"],
  ])("refuses %s as one path after NFC and full case folding", (_, first, second) => {
    expect(pathRefusal(first, [first, second])).toBe(`"${first}" appears twice, once spelled in another case`);
    expect(pathRefusal(second, [first, second])).toBe(`"${second}" appears twice, once spelled in another case`);
  });

  it.each([
    ["\u00c9", "e\u0301/a.md"],
    ["\u00e9", "E\u0301/b.md"],
  ])("refuses a file %s in NFC beside a folder of %s in NFD as a file and also a folder", (file, inFolder) => {
    const all = [file, inFolder];
    expect(pathRefusal(file, all)).toBe(`"${file}" is a file and also a folder`);
    expect(pathRefusal(inFolder, all)).toBe(`"${inFolder}" is a file and also a folder`);
  });

  it("refuses a file \u017f beside a folder S/ as a file and also a folder", () => {
    expect(pathRefusal("\u017f", ["\u017f", "S/b.md"])).toBe(`"\u017f" is a file and also a folder`);
  });

  it("accepts two paths no rule joins, and keeps dotless \u0131 apart from i as full case folding does", () => {
    expect(pathRefusal("a.md", ["a.md", "b.md"])).toBeUndefined();
    expect(pathRefusal("b.md", ["a.md", "b.md"])).toBeUndefined();
    expect(pathRefusal("\u0131.md", ["\u0131.md", "i.md"])).toBeUndefined();
    expect(pathRefusal("i.md", ["\u0131.md", "i.md"])).toBeUndefined();
    const apart = ["SKILL.md", "\u00e9.md", "e.md", "s.md", "ss/\u00df.md", "\u00f1/a.md"];
    for (const path of apart) expect(pathRefusal(path, apart)).toBeUndefined();
  });
});

const live = (name: string): Skill => ({ id: `id-${name}`, name, description: "d", digest: "0".repeat(64), size: 1, files: 1 });

function candidate(folder: string, files: { path: string; size: number }[], name?: string): Candidate {
  return { folder, path: folder, dir: {} as FileSystemDirectoryHandle, files: files.map((f) => ({ ...f, file: {} as File })), name };
}

describe("inspect", () => {
  it("walks the skill and reads the frontmatter name from SKILL.md", async () => {
    const [found] = await pick(dir("review", { "SKILL.md": skillText("review-x"), "a.md": "x" }));
    const made = await inspect(found!);
    expect(made.name).toBe("review-x");
    expect(made.files.map((f) => f.path).sort()).toEqual(["SKILL.md", "a.md"]);
  });

  it("leaves the name unread when SKILL.md cannot be read", async () => {
    const [found] = await pick(dir("review", { "SKILL.md": UNREADABLE }));
    const made = await inspect(found!);
    expect(made.name).toBeUndefined();
    expect(made.files).toHaveLength(1);
  });

  it("leaves the name unread when the frontmatter has none", async () => {
    const [found] = await pick(dir("review", { "SKILL.md": "no frontmatter" }));
    expect((await inspect(found!)).name).toBeUndefined();
  });
});

describe("review", () => {
  it("marks a skill new, or replaces when a live skill has the previewed name", () => {
    const rows = review([candidate("a", [{ path: "SKILL.md", size: 10 }], "a"), candidate("b", [{ path: "SKILL.md", size: 5 }], "b")], [live("b")]);
    expect(rows.map((r) => [r.folder, r.name, r.size, r.files, r.state])).toEqual([
      ["a", "a", 10, 1, "new"],
      ["b", "b", 5, 1, "replaces"],
    ]);
  });

  it("keeps a skill with no readable name importable as new", () => {
    const [row] = review([candidate("a", [{ path: "SKILL.md", size: 1 }])], [live("a")]);
    expect(row).toMatchObject({ state: "new", name: undefined });
  });

  it("marks a later skill replaces, with a note naming the earlier folder, when it previews the same name", () => {
    const rows = review([candidate("first", [{ path: "SKILL.md", size: 1 }], "same"), candidate("second", [{ path: "SKILL.md", size: 1 }], "same"), candidate("third", [{ path: "SKILL.md", size: 1 }])], []);
    expect(rows.map((r) => r.state)).toEqual(["new", "replaces", "new"]);
    expect(rows[0]!.note).toBeUndefined();
    expect(rows[1]!.note).toBe('same name as "first", earlier in this pick');
    expect(rows[1]!.reason).toBeUndefined();
  });

  it("marks both replaces when a live skill also has the name, and notes only the later one", () => {
    const rows = review([candidate("first", [{ path: "SKILL.md", size: 1 }], "same"), candidate("second", [{ path: "SKILL.md", size: 1 }], "same")], [live("same")]);
    expect(rows.map((r) => r.state)).toEqual(["replaces", "replaces"]);
    expect(rows.map((r) => r.note)).toEqual([undefined, 'same name as "first", earlier in this pick']);
  });

  it("does not count an earlier refused skill as holding the name", () => {
    const over = [{ path: "SKILL.md", size: SKILL_MAX_BYTES + 1 }];
    const rows = review([candidate("first", over, "same"), candidate("second", [{ path: "SKILL.md", size: 1 }], "same")], []);
    expect(rows.map((r) => r.state)).toEqual(["refused", "new"]);
    expect(rows[1]!.note).toBeUndefined();
  });

  it("leaves two skills with no readable name both new, with no note", () => {
    const rows = review([candidate("a", [{ path: "SKILL.md", size: 1 }]), candidate("b", [{ path: "SKILL.md", size: 1 }])], []);
    expect(rows.map((r) => [r.state, r.note])).toEqual([
      ["new", undefined],
      ["new", undefined],
    ]);
  });

  it("refuses a skill over the byte cap and lists its five largest files, largest first", () => {
    const files = [1, 2, 3, 4, 5, 6].map((n) => ({ path: `f${n}`, size: n * 1000 }));
    files.push({ path: "SKILL.md", size: SKILL_MAX_BYTES });
    const [row] = review([candidate("big", files, "big")], []);
    expect(row!.state).toBe("refused");
    expect(row!.reason).toMatch(/10 MB/);
    expect(row!.largest).toEqual([
      { path: "SKILL.md", size: SKILL_MAX_BYTES },
      { path: "f6", size: 6000 },
      { path: "f5", size: 5000 },
      { path: "f4", size: 4000 },
      { path: "f3", size: 3000 },
    ]);
  });

  it("refuses a skill over the file cap and lists its largest files", () => {
    const files = Array.from({ length: SKILL_MAX_FILES + 1 }, (_, n) => ({ path: n === 0 ? "SKILL.md" : `f/${n}`, size: n }));
    const [row] = review([candidate("many", files, "many")], []);
    expect(row!.state).toBe("refused");
    expect(row!.reason).toBe("A skill may hold at most 10 MB in 2,000 files. This one holds more than 2,000 files.");
    expect(row!.largest).toHaveLength(5);
    expect(row!.largest![0]).toEqual({ path: `f/${SKILL_MAX_FILES}`, size: SKILL_MAX_FILES });
  });

  it("allows a skill exactly at both caps", () => {
    const files = Array.from({ length: SKILL_MAX_FILES }, (_, n) => ({ path: n === 0 ? "SKILL.md" : `f/${n}`, size: 0 }));
    files[0]!.size = SKILL_MAX_BYTES;
    expect(review([candidate("edge", files, "edge")], [])[0]!.state).toBe("new");
  });

  it("refuses a skill with a path that breaks a rule, and names the path", () => {
    const long = "x".repeat(300);
    const [row] = review([candidate("odd", [{ path: "SKILL.md", size: 1 }, { path: long, size: 1 }], "odd")], []);
    expect(row!.state).toBe("refused");
    expect(row!.reason).toContain(long);
    expect(row!.largest).toBeUndefined();
  });

  it("refuses colliding paths", () => {
    const [row] = review([candidate("odd", [{ path: "SKILL.md", size: 1 }, { path: "a", size: 1 }, { path: "a/b", size: 1 }], "odd")], []);
    expect(row!.state).toBe("refused");
    expect(row!.reason).toContain("a");
  });
});

function parse(bytes: Uint8Array) {
  const text = new TextDecoder();
  const field = (block: Uint8Array, at: number, len: number) => text.decode(block.subarray(at, at + len)).replace(/\0.*$/s, "");
  const out: { name: string; prefix: string; size: number; mode: string; typeflag: string; data: Uint8Array; checksum: boolean; magic: string; version: string; mtime: string; uid: string }[] = [];
  let at = 0;
  while (at + 512 <= bytes.length) {
    const block = bytes.subarray(at, at + 512);
    if (block.every((b) => b === 0)) break;
    const stored = parseInt(field(block, 148, 8).trim(), 8);
    const copy = block.slice();
    copy.fill(0x20, 148, 156);
    const sum = copy.reduce((a, b) => a + b, 0);
    const size = parseInt(field(block, 124, 12), 8);
    out.push({
      name: field(block, 0, 100),
      mode: field(block, 100, 8),
      uid: field(block, 108, 8),
      size,
      mtime: field(block, 136, 12),
      typeflag: field(block, 156, 1),
      magic: text.decode(block.subarray(257, 263)),
      version: text.decode(block.subarray(263, 265)),
      prefix: field(block, 345, 155),
      checksum: stored === sum && block[154] === 0 && block[155] === 0x20,
      data: bytes.subarray(at + 512, at + 512 + size),
    });
    at += 512 + Math.ceil(size / 512) * 512;
  }
  return { entries: out, tail: bytes.length - at, end: bytes.subarray(at) };
}

const bytesOf = (s: string) => new TextEncoder().encode(s);

describe("tar", () => {
  it("writes a ustar header per file with a valid checksum, padded data and two zero blocks at the end", () => {
    const out = tar([
      { path: "SKILL.md", data: bytesOf("hello") },
      { path: "scripts/run.sh", data: new Uint8Array(700).fill(7) },
      { path: "empty.txt", data: new Uint8Array(0) },
    ]);
    expect(out.length % 512).toBe(0);
    const parsed = parse(out);
    expect(parsed.entries.map((e) => [e.name, e.prefix, e.size])).toEqual([
      ["SKILL.md", "", 5],
      ["scripts/run.sh", "", 700],
      ["empty.txt", "", 0],
    ]);
    for (const entry of parsed.entries) {
      expect(entry.checksum).toBe(true);
      expect(entry.typeflag).toBe("0");
      expect(entry.magic).toBe("ustar\0");
      expect(entry.version).toBe("00");
    }
    expect(new TextDecoder().decode(parsed.entries[0]!.data)).toBe("hello");
    expect(Array.from(parsed.entries[1]!.data)).toEqual(new Array(700).fill(7));
    expect(parsed.end.length).toBe(1024);
    expect(parsed.end.every((b) => b === 0)).toBe(true);
    expect(out.length).toBe(512 + 512 + 512 + 1024 + 512 + 1024);
  });

  it("splits a path over 100 bytes at one slash into prefix and name", () => {
    const path = `${"d".repeat(120)}/${"f".repeat(90)}`;
    const [entry] = parse(tar([{ path, data: bytesOf("x") }])).entries;
    expect(entry!.prefix).toBe("d".repeat(120));
    expect(entry!.name).toBe("f".repeat(90));
    expect(entry!.checksum).toBe(true);
  });

  it("keeps a multi-byte name whole in its field", () => {
    const path = `${"é".repeat(40)}/${"ü".repeat(50)}`;
    const [entry] = parse(tar([{ path, data: bytesOf("x") }])).entries;
    expect(`${entry!.prefix}/${entry!.name}`).toBe(path);
  });

  it("writes mode, uid and size as NUL-terminated octal", () => {
    const out = tar([{ path: "a", data: new Uint8Array(8) }]);
    const text = new TextDecoder();
    expect(text.decode(out.subarray(100, 108))).toMatch(/^[0-7]{7}\0$/);
    expect(text.decode(out.subarray(124, 136))).toBe("00000000010\0");
  });

  it("writes only the end blocks for no files", () => {
    expect(tar([]).length).toBe(1024);
  });
});

describe("bundle", () => {
  it("reads each file and builds the archive", async () => {
    const root = dir("s", { "SKILL.md": skillText("s"), refs: { "a.md": "aaa" } });
    const [found] = await pick(root);
    const made = await inspect(found!);
    const parsed = parse(await bundle(made));
    expect(parsed.entries.map((e) => e.name).sort()).toEqual(["SKILL.md", "refs/a.md"]);
    expect(new TextDecoder().decode(parsed.entries.find((e) => e.name === "refs/a.md")!.data)).toBe("aaa");
  });
});
