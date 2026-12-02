import { useState } from "react";
import { plural } from "./labels";
import { exportLessons } from "./lessonsApi";
import { get, type SkillHandle } from "./skillHandles";
import { SKILL_NAME_PATTERN } from "./generated/limits";
import { canPick, frontmatterName } from "./skillPicker";

const REFERENCES = "references";
export const LESSONS_FILE = "field-lessons.md";
const REVOKE_AFTER_MS = 60_000;

const stub = (name: string) => `# ${name} field lessons`;
const SKILL_FILE = "SKILL.md";

export interface Writable {
  id: string;
  text: string;
}

type Ask = (handle: FileSystemDirectoryHandle) => Promise<void>;

interface WritableFolder extends FileSystemDirectoryHandle {
  requestPermission(options: { mode: "readwrite" }): Promise<PermissionState>;
}

interface PickerWindow {
  showDirectoryPicker?: (options?: { mode?: "read" | "readwrite" }) => Promise<FileSystemDirectoryHandle>;
}

export const canWrite = canPick;

export const isAbort = (error: unknown) => error instanceof DOMException && error.name === "AbortError";

const isNotFound = (error: unknown) => error instanceof DOMException && error.name === "NotFoundError";

export const isRefusedPicker = (error: unknown) => error instanceof DOMException && (error.name === "SecurityError" || error.name === "NotAllowedError");

export const downloadName = (name: string) => `${name}-${LESSONS_FILE}`;

const ENTRY_START = /^(- |\* |#|\d+\. )/;

function entries(text: string): Set<string> {
  const found = new Set<string>();
  let piece: string[] = [];
  const close = () => {
    let from = 0;
    let to = piece.length;
    while (from < to && piece[from]!.trim() === "") from += 1;
    while (to > from && piece[to - 1]!.trim() === "") to -= 1;
    if (to > from) found.add(piece.slice(from, to).join("\n"));
    piece = [];
  };
  for (const line of text.split("\n")) {
    if (ENTRY_START.test(line)) close();
    piece.push(line);
  }
  close();
  return found;
}

function standsAlone(text: string, lesson: string): boolean {
  const lines = text.split("\n");
  const want = lesson.split("\n");
  const blank = (at: number) => at < 0 || at >= lines.length || lines[at]!.trim() === "";
  for (let at = 0; at + want.length <= lines.length; at += 1) {
    if (blank(at - 1) && blank(at + want.length) && want.every((line, n) => lines[at + n] === line)) return true;
  }
  return false;
}

export function addition(file: string, lessons: Writable[]): { suffix: string; ids: string[] } {
  let text = file.replace(/\r\n/g, "\n");
  const present = entries(text);
  let suffix = "";
  for (const lesson of lessons) {
    if (present.has(lesson.text) || standsAlone(text, lesson.text)) continue;
    const before = `${text.endsWith("\n") ? "" : "\n"}\n`;
    text += before + lesson.text;
    suffix += before + lesson.text;
    present.add(lesson.text);
  }
  return { suffix, ids: lessons.map((l) => l.id) };
}

export function downloadText(lessons: Writable[]): string {
  return addition("\n", lessons).suffix;
}

async function grant(handle: FileSystemDirectoryHandle): Promise<void> {
  if ((await (handle as WritableFolder).requestPermission({ mode: "readwrite" })) !== "granted") throw new Error(`This browser may not write to ${handle.name}.`);
}

export function askOnce(): Ask {
  const asked: { handle: FileSystemDirectoryHandle; answer: Promise<void> }[] = [];
  return async (handle) => {
    for (const seen of asked) {
      if (await seen.handle.isSameEntry(handle)) return seen.answer;
    }
    const answer = grant(handle);
    asked.push({ handle, answer });
    return answer;
  };
}

async function folderOf(entry: SkillHandle): Promise<FileSystemDirectoryHandle> {
  let dir = entry.handle;
  for (const part of entry.path.split("/").filter((p) => p !== "")) dir = await dir.getDirectoryHandle(part);
  return dir;
}

interface LessonsFile {
  handle: FileSystemFileHandle;
  text: string;
  size: number;
  created: boolean;
}

async function lessonsFile(dir: FileSystemDirectoryHandle, name: string): Promise<LessonsFile> {
  const references = await dir.getDirectoryHandle(REFERENCES, { create: true });
  try {
    const handle = await references.getFileHandle(LESSONS_FILE);
    const file = await handle.getFile();
    if (file.size === 0) return { handle, text: stub(name), size: 0, created: true };
    return { handle, text: await file.text(), size: file.size, created: false };
  } catch (error) {
    if (!isNotFound(error)) throw error;
    return { handle: await references.getFileHandle(LESSONS_FILE, { create: true }), text: stub(name), size: 0, created: true };
  }
}

function locked<T>(name: string, work: () => Promise<T>): Promise<T> {
  return "locks" in navigator ? navigator.locks.request(`foundry-lessons:${name}`, work) : work();
}

export async function writeLessons(entry: SkillHandle, name: string, lessons: Writable[], ask: Ask = grant): Promise<string[]> {
  await ask(entry.handle);
  return locked(name, () => appendLessons(entry, name, lessons));
}

async function appendLessons(entry: SkillHandle, name: string, lessons: Writable[]): Promise<string[]> {
  const dir = await folderOf(entry);
  const file = await lessonsFile(dir, name);
  const { suffix, ids } = addition(file.text, lessons);
  if (suffix === "" && !file.created) return ids;
  const out = await file.handle.createWritable({ keepExistingData: !file.created });
  try {
    if (file.created) {
      await out.write(file.text + suffix);
    } else {
      await out.seek(file.size);
      await out.write(file.text.includes("\r\n") ? suffix.replace(/\n/g, "\r\n") : suffix);
    }
  } catch (error) {
    await out.abort().catch(() => {});
    throw error;
  }
  await out.close();
  return ids;
}

type SkillFile = { kind: "missing" } | { kind: "unnamed" } | { kind: "named"; name: string };

async function skillOf(dir: FileSystemDirectoryHandle): Promise<SkillFile> {
  let file: FileSystemFileHandle;
  try {
    file = await dir.getFileHandle(SKILL_FILE);
  } catch {
    return { kind: "missing" };
  }
  let name: string | undefined;
  try {
    name = frontmatterName(await (await file.getFile()).text());
  } catch {
    name = undefined;
  }
  return name !== undefined && new RegExp(SKILL_NAME_PATTERN).test(name) ? { kind: "named", name } : { kind: "unnamed" };
}

async function childSkillOf(dir: FileSystemDirectoryHandle, name: string): Promise<SkillFile> {
  let child: FileSystemDirectoryHandle;
  try {
    child = await dir.getDirectoryHandle(name);
  } catch {
    return { kind: "missing" };
  }
  return skillOf(child);
}

export async function repick(name: string): Promise<SkillHandle | undefined> {
  let handle: FileSystemDirectoryHandle;
  try {
    handle = await (globalThis as PickerWindow).showDirectoryPicker!({ mode: "readwrite" });
  } catch (error) {
    if (isAbort(error)) return undefined;
    throw error;
  }
  const skill = await skillOf(handle);
  if (skill.kind === "named" && skill.name === name) return { handle, path: "" };
  if (skill.kind === "unnamed" && handle.name === name) return { handle, path: "" };
  const child = await childSkillOf(handle, name);
  if (child.kind === "unnamed" || (child.kind === "named" && child.name === name)) return { handle, path: name };
  if (child.kind === "named") throw new Error(`That folder's ${name}/${SKILL_FILE} holds the skill ${child.name}, not ${name}.`);
  if (skill.kind === "named") throw new Error(`That folder holds the skill ${skill.name}, not ${name}.`);
  if (skill.kind === "unnamed") throw new Error(`That folder's ${SKILL_FILE} gives no skill name this page can read, and the folder is not named ${name}.`);
  throw new Error(`That folder has neither ${SKILL_FILE} nor ${name}/${SKILL_FILE}.`);
}

async function writeAndExport(entry: SkillHandle, name: string, lessons: Writable[], ask?: Ask): Promise<number> {
  const ids = await writeLessons(entry, name, lessons, ask);
  await exportLessons(ids);
  return ids.length;
}

async function stored(name: string): Promise<SkillHandle | undefined> {
  try {
    return await get(name);
  } catch {
    return undefined;
  }
}

async function writeStored(name: string, lessons: Writable[], ask?: Ask): Promise<number | undefined> {
  const entry = await stored(name);
  if (!entry) return undefined;
  try {
    return await writeAndExport(entry, name, lessons, ask);
  } catch (error) {
    if (isNotFound(error)) return undefined;
    throw error;
  }
}

export type RowWrite = { kind: "wrote"; count: number } | { kind: "cancelled" } | { kind: "picker refused" };

export async function writeSkill(name: string, lessons: Writable[]): Promise<RowWrite> {
  const count = await writeStored(name, lessons);
  if (count !== undefined) return { kind: "wrote", count };
  let chosen: SkillHandle | undefined;
  try {
    chosen = await repick(name);
  } catch (error) {
    if (isRefusedPicker(error)) return { kind: "picker refused" };
    throw error;
  }
  if (!chosen) return { kind: "cancelled" };
  return { kind: "wrote", count: await writeAndExport(chosen, name, lessons) };
}

export type AllWrite = { kind: "wrote"; count: number } | { kind: "missed" } | { kind: "failed"; error: unknown };

export interface AllReport {
  lessons: number;
  written: number;
  missed: number;
}

export async function writeEvery(skills: { name: string; lessons: Writable[] }[], each: (name: string, outcome: AllWrite) => void): Promise<AllReport> {
  const ask = askOnce();
  const report: AllReport = { lessons: 0, written: 0, missed: 0 };
  for (const { name, lessons } of skills) {
    let outcome: AllWrite;
    try {
      const count = await writeStored(name, lessons, ask);
      outcome = count === undefined ? { kind: "missed" } : { kind: "wrote", count };
    } catch (error) {
      outcome = isAbort(error) ? { kind: "missed" } : { kind: "failed", error };
    }
    if (outcome.kind === "wrote") {
      report.lessons += outcome.count;
      report.written += 1;
    } else {
      report.missed += 1;
    }
    each(name, outcome);
  }
  return report;
}

export async function downloadAndExport(name: string, lessons: Writable[]): Promise<number> {
  const ids = download(name, lessons);
  await exportLessons(ids);
  return ids.length;
}

function download(name: string, lessons: Writable[]): string[] {
  const url = URL.createObjectURL(new Blob([downloadText(lessons)], { type: "text/markdown" }));
  setTimeout(() => URL.revokeObjectURL(url), REVOKE_AFTER_MS);
  const link = document.createElement("a");
  link.href = url;
  link.download = downloadName(name);
  link.hidden = true;
  document.body.append(link);
  try {
    link.click();
  } finally {
    link.remove();
  }
  return lessons.map((l) => l.id);
}

export type Written = { kind: "wrote" | "downloaded"; count: number; file: string } | { kind: "failed"; message: string };

const WRITE_FAILED = "Could not write the lessons.";

export const writeText = (count: number) => `Write ${plural(count, "lesson")} to folder`;

export const messageOf = (error: unknown, fallback: string) => (error instanceof Error || error instanceof DOMException ? error.message : fallback);

export function useLessonWrites(queue: { name: string; lessons: Writable[] }[], writes: boolean, reread: () => unknown) {
  const [results, setResults] = useState<Record<string, Written>>({});
  const [busy, setBusy] = useState<Set<string>>(new Set());
  const [writingAll, setWritingAll] = useState(false);
  const [report, setReport] = useState<string | null>(null);
  const result = (name: string, outcome: Written | undefined) =>
    setResults((now) => {
      const next = { ...now };
      if (outcome) next[name] = outcome;
      else delete next[name];
      return next;
    });
  const hold = (names: string[], on: boolean) =>
    setBusy((now) => {
      const next = new Set(now);
      for (const name of names) {
        if (on) next.add(name);
        else next.delete(name);
      }
      return next;
    });

  const writeOne = async (name: string) => {
    const lessons = queue.find((q) => q.name === name)?.lessons ?? [];
    if (lessons.length === 0) return;
    hold([name], true);
    result(name, undefined);
    try {
      if (!writes) {
        const count = await downloadAndExport(name, lessons);
        result(name, { kind: "downloaded", count, file: downloadName(name) });
        return;
      }
      const outcome = await writeSkill(name, lessons);
      if (outcome.kind === "wrote") result(name, { kind: "wrote", count: outcome.count, file: LESSONS_FILE });
      if (outcome.kind === "picker refused") result(name, { kind: "failed", message: `This browser could not open the folder picker from that click. Choose ${writeText(lessons.length)} again to pick the skill's folder.` });
    } catch (error) {
      if (!isAbort(error)) result(name, { kind: "failed", message: messageOf(error, WRITE_FAILED) });
    } finally {
      hold([name], false);
      void reread();
    }
  };

  const writeAll = async () => {
    const names = queue.map((q) => q.name);
    setWritingAll(true);
    setReport(null);
    hold(names, true);
    for (const name of names) result(name, undefined);
    try {
      const { lessons, written, missed } = await writeEvery(queue, (name, outcome) => {
        if (outcome.kind === "wrote") result(name, { kind: "wrote", count: outcome.count, file: LESSONS_FILE });
        if (outcome.kind === "failed") result(name, { kind: "failed", message: messageOf(outcome.error, WRITE_FAILED) });
        hold([name], false);
      });
      setReport(`Wrote ${plural(lessons, "lesson")} to ${plural(written, "skill")}.${missed > 0 ? ` ${plural(missed, "skill")} ${missed === 1 ? "was" : "were"} not written.` : ""}`);
    } finally {
      setWritingAll(false);
      void reread();
    }
  };

  return { results, busy, writingAll, report, writeOne, writeAll };
}
