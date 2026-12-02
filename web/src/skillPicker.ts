import type { Skill } from "./api";
import { sizeText } from "./Attachments";
import { SKILL_MAX_BYTES, SKILL_MAX_FILES, USTAR_NAME_BYTES, USTAR_PREFIX_BYTES } from "./generated/limits";

export const IGNORED = [".git", "node_modules", ".venv", "__pycache__", ".DS_Store"];

const SKILL_FILE = "SKILL.md";
const LARGEST = 5;
const BLOCK = 512;
const encoder = new TextEncoder();

interface PickerWindow {
  showDirectoryPicker?: (options?: { mode?: "read" | "readwrite" }) => Promise<FileSystemDirectoryHandle>;
}

export interface Found {
  folder: string;
  path: string;
  dir: FileSystemDirectoryHandle;
}

export interface Walked {
  path: string;
  size: number;
  file: File;
}

export interface Candidate extends Found {
  files: Walked[];
  name?: string | undefined;
}

export interface Row {
  folder: string;
  name?: string | undefined;
  size: number;
  files: number;
  state: "new" | "replaces" | "refused";
  reason?: string;
  note?: string;
  largest?: { path: string; size: number }[];
}

export function canPick(): boolean {
  return typeof (globalThis as PickerWindow).showDirectoryPicker === "function";
}

export async function choose(): Promise<FileSystemDirectoryHandle | undefined> {
  try {
    return await (globalThis as PickerWindow).showDirectoryPicker!({ mode: "read" });
  } catch (error) {
    if (error instanceof DOMException && error.name === "AbortError") return undefined;
    throw error;
  }
}

async function children(dir: FileSystemDirectoryHandle): Promise<(FileSystemDirectoryHandle | FileSystemFileHandle)[]> {
  const out: (FileSystemDirectoryHandle | FileSystemFileHandle)[] = [];
  for await (const entry of dir.values()) out.push(entry);
  return out;
}

export async function pick(root: FileSystemDirectoryHandle): Promise<Found[]> {
  const top = await children(root);
  if (top.some((e) => e.kind === "file" && e.name === SKILL_FILE)) return [{ folder: root.name, path: "", dir: root }];
  const found: Found[] = [];
  for (const entry of top) {
    if (entry.kind !== "directory" || IGNORED.includes(entry.name)) continue;
    const inside = await children(entry);
    if (inside.some((e) => e.kind === "file" && e.name === SKILL_FILE)) found.push({ folder: entry.name, path: entry.name, dir: entry });
  }
  return found.sort((a, b) => (a.folder < b.folder ? -1 : a.folder > b.folder ? 1 : 0));
}

export async function walk(dir: FileSystemDirectoryHandle, prefix = "", out: Walked[] = []): Promise<Walked[]> {
  for await (const entry of dir.values()) {
    if (out.length > SKILL_MAX_FILES) break;
    if (IGNORED.includes(entry.name)) continue;
    const path = `${prefix}${entry.name}`;
    if (entry.kind === "directory") {
      await walk(entry, `${path}/`, out);
    } else {
      const file = await entry.getFile();
      out.push({ path, size: file.size, file });
    }
  }
  return out;
}

export function frontmatterName(text: string): string | undefined {
  const lines = text.split("\n").map((line) => line.replace(/\r$/, ""));
  if (lines[0] !== "---") return undefined;
  const end = lines.indexOf("---", 1);
  if (end < 0) return undefined;
  for (const line of lines.slice(1, end)) {
    const match = /^name:(.*)$/.exec(line);
    if (match) return unquoted(match[1]!.trim()) || undefined;
  }
  return undefined;
}

function unquoted(value: string): string {
  const quote = value[0];
  return value.length >= 2 && (quote === '"' || quote === "'") && value.endsWith(quote) ? value.slice(1, -1).trim() : value;
}

export async function inspect(found: Found): Promise<Candidate> {
  const files = await walk(found.dir);
  const skill = files.find((f) => f.path === SKILL_FILE);
  let name: string | undefined;
  try {
    name = skill && frontmatterName(await skill.file.text());
  } catch {
    name = undefined;
  }
  return { ...found, files, name };
}

function ancestors(path: string): string[] {
  const parts = path.split("/");
  return parts.slice(0, -1).map((_, n) => parts.slice(0, n + 1).join("/"));
}

const DOTLESS_I = "\u0131";

function canonicalCaseless(path: string): string {
  return path.normalize("NFD").split(DOTLESS_I).map((part) => part.toLowerCase().toUpperCase()).join(DOTLESS_I).normalize("NFD");
}

interface Index {
  counts: Map<string, number>;
  folders: Set<string>;
}

function indexOf(all: string[]): Index {
  const counts = new Map<string, number>();
  const folders = new Set<string>();
  for (const path of all) {
    const folded = canonicalCaseless(path);
    counts.set(folded, (counts.get(folded) ?? 0) + 1);
    for (const folder of ancestors(folded)) folders.add(folder);
  }
  return { counts, folders };
}

function refusalIn(path: string, { counts, folders }: Index): string | undefined {
  if (path.includes("\0")) return `"${path}" holds a NUL byte`;
  if (/\p{Cs}/u.test(path)) return `"${path}" cannot be written as UTF-8`;
  if (path.startsWith("/")) return `"${path}" is not a relative path`;
  if (path.split("/").some((part) => part === "" || part === "." || part === "..")) return `"${path}" has a part that is empty, "." or ".."`;
  if (split(path) === undefined) return `"${path}" does not fit ustar's fields: a name of at most ${USTAR_NAME_BYTES} bytes, after a folder of at most ${USTAR_PREFIX_BYTES} bytes`;
  const folded = canonicalCaseless(path);
  if ((counts.get(folded) ?? 0) > 1) return `"${path}" appears twice, once spelled in another case`;
  if (folders.has(folded) || ancestors(folded).some((folder) => counts.has(folder))) return `"${path}" is a file and also a folder`;
  return undefined;
}

export function pathRefusal(path: string, all: string[]): string | undefined {
  return refusalIn(path, indexOf(all));
}

export function countText(files: number, size: number, between = ", "): string {
  if (files > SKILL_MAX_FILES) return `more than ${SKILL_MAX_FILES.toLocaleString("en-US")} files`;
  return `${files.toLocaleString("en-US")} ${files === 1 ? "file" : "files"}${between}${sizeText(size)}`;
}

function rowOf(candidate: Candidate, live: Skill[]): Row {
  const size = candidate.files.reduce((total, f) => total + f.size, 0);
  const files = candidate.files.length;
  const base = { folder: candidate.folder, name: candidate.name, size, files };
  if (size > SKILL_MAX_BYTES || files > SKILL_MAX_FILES) {
    const largest = [...candidate.files]
      .sort((a, b) => b.size - a.size)
      .slice(0, LARGEST)
      .map((f) => ({ path: f.path, size: f.size }));
    const reason = `A skill may hold at most ${sizeText(SKILL_MAX_BYTES)} in ${SKILL_MAX_FILES.toLocaleString("en-US")} files. This one holds ${countText(files, size)}.`;
    return { ...base, state: "refused", reason, largest };
  }
  const index = indexOf(candidate.files.map((f) => f.path));
  for (const f of candidate.files) {
    const reason = refusalIn(f.path, index);
    if (reason) return { ...base, state: "refused", reason };
  }
  const replaces = candidate.name !== undefined && live.some((s) => s.name === candidate.name);
  return { ...base, state: replaces ? "replaces" : "new" };
}

export function review(candidates: Candidate[], live: Skill[]): Row[] {
  const taken = new Map<string, string>();
  return candidates.map((c) => {
    const row = rowOf(c, live);
    if (row.state === "refused" || c.name === undefined) return row;
    const earlier = taken.get(c.name);
    if (earlier !== undefined) return { ...row, state: "replaces", note: `same name as "${earlier}", earlier in this pick` };
    taken.set(c.name, c.folder);
    return row;
  });
}

function octal(value: number, width: number): string {
  return `${value.toString(8).padStart(width - 1, "0")}\0`;
}

function put(block: Uint8Array, at: number, text: string | Uint8Array, width: number) {
  const bytes = typeof text === "string" ? encoder.encode(text) : text;
  block.set(bytes.subarray(0, width), at);
}

function split(path: string): { prefix: Uint8Array; name: Uint8Array } | undefined {
  const bytes = encoder.encode(path);
  if (bytes.length <= USTAR_NAME_BYTES) return { prefix: new Uint8Array(0), name: bytes };
  const at = bytes.findIndex((b, i) => b === 0x2f && i <= USTAR_PREFIX_BYTES && bytes.length - i - 1 <= USTAR_NAME_BYTES);
  return at < 0 ? undefined : { prefix: bytes.subarray(0, at), name: bytes.subarray(at + 1) };
}

function header(path: string, size: number): Uint8Array {
  const block = new Uint8Array(BLOCK);
  const { prefix, name } = split(path)!;
  put(block, 0, name, 100);
  put(block, 100, octal(0o644, 8), 8);
  put(block, 108, octal(0, 8), 8);
  put(block, 116, octal(0, 8), 8);
  put(block, 124, octal(size, 12), 12);
  put(block, 136, octal(0, 12), 12);
  block.fill(0x20, 148, 156);
  block[156] = 0x30;
  put(block, 257, "ustar\0", 6);
  put(block, 263, "00", 2);
  put(block, 329, octal(0, 8), 8);
  put(block, 337, octal(0, 8), 8);
  put(block, 345, prefix, 155);
  const sum = block.reduce((total, b) => total + b, 0);
  put(block, 148, `${sum.toString(8).padStart(6, "0")}\0 `, 8);
  return block;
}

export function tar(files: { path: string; data: Uint8Array }[]): Uint8Array<ArrayBuffer> {
  const padded = (n: number) => Math.ceil(n / BLOCK) * BLOCK;
  const total = files.reduce((sum, f) => sum + BLOCK + padded(f.data.length), 0) + 2 * BLOCK;
  const out = new Uint8Array(total);
  let at = 0;
  for (const f of files) {
    out.set(header(f.path, f.data.length), at);
    out.set(f.data, at + BLOCK);
    at += BLOCK + padded(f.data.length);
  }
  return out;
}

export async function bundle(candidate: Candidate): Promise<Uint8Array<ArrayBuffer>> {
  const files = await Promise.all(candidate.files.map(async (f) => ({ path: f.path, data: new Uint8Array(await f.file.arrayBuffer()) })));
  return tar(files);
}
