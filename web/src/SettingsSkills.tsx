import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useRef, useState, useSyncExternalStore } from "react";
import type { Skill, SharedSettings } from "./api";
import { sizeText } from "./Attachments";
import type { HeldLesson } from "./generated/rest";
import { plural } from "./labels";
import { askOnce, canWrite, download, downloadName, isAbort, isNotFound, isRefusedPicker, LESSONS_FILE, repick, writeLessons, type Writable } from "./lessonWrite";
import type { SkillHandle } from "./skillHandles";
import { exportLessons, listLessons, removeLesson } from "./lessonsApi";
import { button, dangerButton, primaryButton } from "./Modal";
import { Page, type PageProps } from "./SettingsPage";
import { removeSkill, uploadSkill } from "./skillApi";
import * as handles from "./skillHandles";
import { bundle, canPick, choose, countText, inspect, pick, review, type Candidate, type Row } from "./skillPicker";

const NEEDS_CHROME = "Adding skills needs Chrome or Edge, with Foundry open at localhost or over HTTPS.";
const NO_SKILL = "That folder has no SKILL.md, and no folder in it has one.";
const DOWNLOAD_TITLE = "The next upload drops downloaded lessons, whether or not they were pasted.";
const LESSON_LINES = 3;

const lessonsKey = ["lessons"];

interface Lessons {
  fresh: HeldLesson[];
  written: HeldLesson[];
}

const noLessons: Lessons = { fresh: [], written: [] };

type Written = { kind: "wrote" | "downloaded"; count: number; file: string } | { kind: "failed"; message: string };

function lessonsBySkill(lessons: HeldLesson[], names: Set<string>): Map<string, Lessons> {
  const by = new Map<string, Lessons>();
  for (const lesson of lessons) {
    if (!names.has(lesson.skill)) continue;
    const held = by.get(lesson.skill) ?? { fresh: [], written: [] };
    (lesson.exported ? held.written : held.fresh).push(lesson);
    by.set(lesson.skill, held);
  }
  return by;
}

const rank = (held: Lessons | undefined) => (held === undefined ? 2 : held.fresh.length > 0 ? 0 : held.written.length > 0 ? 1 : 2);

const WRITE_FAILED = "Could not write the lessons.";

const writeText = (count: number) => `Write ${plural(count, "lesson")} to folder`;

async function writeAndExport(entry: SkillHandle, name: string, fresh: Writable[], ask?: Parameters<typeof writeLessons>[3]): Promise<number> {
  const ids = await writeLessons(entry, name, fresh, ask);
  await exportLessons(ids);
  return ids.length;
}

async function storedHandle(name: string) {
  try {
    return await handles.get(name);
  } catch {
    return undefined;
  }
}

type Outcome = { kind: "imported"; name: string; replaced: boolean; kept: boolean } | { kind: "failed"; message: string };

const messageOf = (error: unknown, fallback: string) => (error instanceof Error || error instanceof DOMException ? error.message : fallback);

interface Review {
  root: FileSystemDirectoryHandle;
  candidates: Candidate[];
  rows: Row[];
  outcomes: Record<number, Outcome>;
  at: { n: number; of: number } | null;
  finished: boolean;
}

interface Adding {
  reading: boolean;
  picked: Review | null;
  none: boolean;
  problem: string | null;
}

const fresh: Adding = { reading: false, picked: null, none: false, problem: null };
let adding = fresh;
const listeners = new Set<() => void>();
function change(next: (now: Adding) => Adding) {
  adding = next(adding);
  for (const listener of listeners) listener();
}
const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => void listeners.delete(listener);
};
const read = () => adding;

function changeReview(next: (now: Review) => Review) {
  change((now) => (now.picked ? { ...now, picked: next(now.picked) } : now));
}

export function forgetAdding() {
  change(() => fresh);
}

type Stamps = SharedSettings["stamps"];

function newer(a: { seq: number; by: string }, b: { seq: number; by: string }): boolean {
  return a.seq > b.seq || (a.seq === b.seq && a.by < b.by);
}

function duplicates(skills: Skill[], stamps: Stamps): Set<string> {
  const stampOf = (s: Skill) => stamps[`skill:${s.id}`] ?? { seq: -1, by: "" };
  const flagged = new Set<string>();
  for (const s of skills) {
    if (skills.some((other) => other.id !== s.id && other.name === s.name && newer(stampOf(other), stampOf(s)))) flagged.add(s.id);
  }
  return flagged;
}

export function SettingsSkills({ state }: PageProps) {
  const skills = Object.values(state.settings.skills ?? {}).sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : a.id < b.id ? -1 : 1));
  const flagged = duplicates(skills, state.settings.stamps);
  const { reading, picked, none, problem } = useSyncExternalStore(subscribe, read);
  const supported = canPick();
  const writes = canWrite();
  const client = useQueryClient();
  const list = useQuery({ queryKey: [...lessonsKey, state.settings.seq], queryFn: listLessons, retry: false, placeholderData: (previous) => previous });
  const held = lessonsBySkill(list.data ?? [], new Set(skills.map((s) => s.name)));
  const rows = [...skills].sort((a, b) => rank(held.get(a.name)) - rank(held.get(b.name)));
  const freshSkills = [...new Set(rows.filter((s) => (held.get(s.name)?.fresh.length ?? 0) > 0).map((s) => s.name))];
  const freshCount = freshSkills.reduce((n, name) => n + held.get(name)!.fresh.length, 0);
  const [results, setResults] = useState<Record<string, Written>>({});
  const [busy, setBusy] = useState<Set<string>>(new Set());
  const [writingAll, setWritingAll] = useState(false);
  const [report, setReport] = useState<string | null>(null);
  const reread = () => client.invalidateQueries({ queryKey: lessonsKey });
  const result = (name: string, outcome: Written | undefined) =>
    setResults((now) => {
      const next = { ...now };
      if (outcome) next[name] = outcome;
      else delete next[name];
      return next;
    });
  const hold = (name: string, on: boolean) =>
    setBusy((now) => {
      const next = new Set(now);
      if (on) next.add(name);
      else next.delete(name);
      return next;
    });

  const writeOne = async (name: string) => {
    const fresh = held.get(name)?.fresh ?? [];
    if (fresh.length === 0) return;
    hold(name, true);
    result(name, undefined);
    try {
      if (!writes) {
        const ids = download(name, fresh);
        await exportLessons(ids);
        result(name, { kind: "downloaded", count: ids.length, file: downloadName(name) });
        return;
      }
      let count: number | undefined;
      const entry = await storedHandle(name);
      if (entry) {
        try {
          count = await writeAndExport(entry, name, fresh);
        } catch (error) {
          if (!isNotFound(error)) throw error;
        }
      }
      if (count === undefined) {
        let chosen: SkillHandle | undefined;
        try {
          chosen = await repick(name);
        } catch (error) {
          if (!isRefusedPicker(error)) throw error;
          result(name, { kind: "failed", message: `This browser could not open the folder picker from that click. Choose ${writeText(fresh.length)} again to pick the skill's folder.` });
          return;
        }
        if (!chosen) return;
        count = await writeAndExport(chosen, name, fresh);
      }
      result(name, { kind: "wrote", count, file: LESSONS_FILE });
    } catch (error) {
      if (!isAbort(error)) result(name, { kind: "failed", message: messageOf(error, WRITE_FAILED) });
    } finally {
      hold(name, false);
      void reread();
    }
  };

  const writeAll = async () => {
    setWritingAll(true);
    setReport(null);
    const ask = askOnce();
    let lessonCount = 0;
    let written = 0;
    let missed = 0;
    for (const name of freshSkills) {
      const fresh = held.get(name)!.fresh;
      hold(name, true);
      result(name, undefined);
      try {
        const entry = await storedHandle(name);
        if (!entry) {
          missed += 1;
          continue;
        }
        const count = await writeAndExport(entry, name, fresh, ask);
        lessonCount += count;
        written += 1;
        result(name, { kind: "wrote", count, file: LESSONS_FILE });
      } catch (error) {
        missed += 1;
        if (!isAbort(error) && !isNotFound(error)) result(name, { kind: "failed", message: messageOf(error, WRITE_FAILED) });
      } finally {
        hold(name, false);
      }
    }
    setReport(`Wrote ${plural(lessonCount, "lesson")} to ${plural(written, "skill")}.${missed > 0 ? ` ${plural(missed, "skill")} ${missed === 1 ? "was" : "were"} not written.` : ""}`);
    setWritingAll(false);
    void reread();
  };

  const add = async () => {
    change((now) => ({ ...now, reading: true, none: false, problem: null }));
    try {
      const root = await choose();
      if (!root) return;
      const found = await pick(root);
      const candidates: Candidate[] = [];
      for (const f of found) candidates.push(await inspect(f));
      if (found.length === 0) {
        change((now) => ({ ...now, none: true }));
        return;
      }
      const picked: Review = { root, candidates, rows: review(candidates, skills), outcomes: {}, at: null, finished: false };
      change((now) => ({ ...now, picked }));
    } catch (error) {
      change((now) => ({ ...now, problem: messageOf(error, "Could not read that folder.") }));
    } finally {
      change((now) => ({ ...now, reading: false }));
    }
  };

  return (
    <Page title="Skills">
      <p className="text-sm text-neutral-400">Skills you add here are kept for the whole fleet, each named by its slash command. Sessions do not get them yet. Add one skill folder, or a library folder holding several.</p>
      <div className="mt-3 flex flex-wrap items-center gap-3">
        <button type="button" onClick={() => void add()} disabled={!supported || reading || picked !== null} className={button}>
          Add skills
        </button>
        {!supported && <p className="text-xs text-neutral-500">{NEEDS_CHROME}</p>}
      </div>
      {none && (
        <p role="status" className="mt-3 text-sm text-amber-300">
          {NO_SKILL}
        </p>
      )}
      {problem && (
        <p role="alert" className="mt-3 text-sm text-red-400">
          {problem}
        </p>
      )}
      {list.isError && (
        <p role="alert" className="mt-3 text-sm text-red-400">
          Could not read the lessons: {list.error.message}
        </p>
      )}
      {freshCount > 0 && (
        <section aria-label="Lessons to write" className="mt-4 flex flex-wrap items-center gap-3 rounded-md border border-sky-400/30 bg-sky-400/5 px-3 py-2.5">
          <p className="min-w-0 flex-1 text-sm text-neutral-200">{`${plural(freshCount, "new lesson")} in ${plural(freshSkills.length, "skill")}. Write them to your skill folders, then run apply-field-lesson there and upload again.`}</p>
          {writes && freshSkills.length > 1 && (
            <button type="button" onClick={() => void writeAll()} disabled={writingAll} className={primaryButton}>
              Write all
            </button>
          )}
        </section>
      )}
      {report && (
        <p role="status" className="mt-2 text-sm text-neutral-300">
          {report}
        </p>
      )}
      {picked && <Importing picked={picked} onClose={() => change((now) => ({ ...now, picked: null }))} />}
      <Library skills={rows} flagged={flagged} held={held} writes={writes} results={results} busy={busy} onWrite={(name) => void writeOne(name)} />
    </Page>
  );
}

function Importing({ picked, onClose }: { picked: Review; onClose: () => void }) {
  const { outcomes, at, finished } = picked;
  const importable = picked.rows.map((row, index) => ({ row, index })).filter(({ row }) => row.state !== "refused");
  const running = at !== null && !finished;

  const run = async () => {
    for (const [n, { index }] of importable.entries()) {
      changeReview((now) => ({ ...now, at: { n: n + 1, of: importable.length } }));
      const candidate = picked.candidates[index]!;
      try {
        const uploaded = await uploadSkill(await bundle(candidate));
        let kept = true;
        try {
          await handles.put(uploaded.name, { handle: picked.root, path: candidate.path });
        } catch {
          kept = false;
        }
        changeReview((now) => ({ ...now, outcomes: { ...now.outcomes, [index]: { kind: "imported", name: uploaded.name, replaced: uploaded.replaced, kept } } }));
      } catch (error) {
        changeReview((now) => ({ ...now, outcomes: { ...now.outcomes, [index]: { kind: "failed", message: messageOf(error, "Upload failed.") } } }));
      }
    }
    changeReview((now) => ({ ...now, finished: true }));
  };

  return (
    <section aria-label="Review" className="mt-4">
      <ul aria-label="Review">
        {picked.rows.map((row, index) => (
          <ReviewRow key={picked.candidates[index]!.path} row={row} outcome={outcomes[index]} />
        ))}
      </ul>
      <div className="mt-3 flex items-center gap-2">
        {!finished && (
          <button type="button" onClick={() => void run()} disabled={running || importable.length === 0} className={primaryButton}>
            Import
          </button>
        )}
        {at && !finished && <span role="status" className="text-xs text-neutral-400">{`${at.n} of ${at.of}`}</span>}
        <button type="button" onClick={onClose} disabled={running} className={button}>
          {finished ? "Done" : "Cancel"}
        </button>
      </div>
    </section>
  );
}

const stateTone = { new: "text-emerald-300", replaces: "text-sky-300", refused: "text-red-300" };

function ReviewRow({ row, outcome }: { row: Row; outcome: Outcome | undefined }) {
  const differs = row.name !== undefined && row.name !== row.folder;
  return (
    <li aria-label={row.folder} className="border-b border-neutral-800 py-3">
      <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1">
        <span className="text-sm font-medium text-neutral-100">{row.folder}</span>
        {differs && <span className="font-mono text-xs text-neutral-400">{row.name}</span>}
        <span className="text-xs text-neutral-500">{countText(row.files, row.size, " · ")}</span>
        <span className={`text-xs ${stateTone[row.state]}`}>{row.state}</span>
        {row.name === undefined && row.state !== "refused" && <span className="text-xs text-neutral-500">Name checked on import</span>}
      </div>
      {row.note && <p className="mt-1 text-xs text-neutral-400">{row.note}</p>}
      {row.reason && <p className="mt-1 text-xs text-red-300">{row.reason}</p>}
      {row.largest && (
        <ul className="mt-1 space-y-0.5 text-xs text-neutral-400">
          {row.largest.map((f) => (
            <li key={f.path} className="flex gap-3">
              <span className="min-w-0 flex-1 truncate font-mono">{f.path}</span>
              <span className="shrink-0">{sizeText(f.size)}</span>
            </li>
          ))}
        </ul>
      )}
      {outcome?.kind === "imported" && <p className="mt-1 text-xs text-emerald-300">{`imported as ${outcome.name}${outcome.replaced ? ", replacing the skill of that name" : ""}${outcome.kept ? "" : "; this browser could not keep the folder"}`}</p>}
      {outcome?.kind === "failed" && (
        <p role="alert" className="mt-1 text-xs text-red-400">
          {outcome.message}
        </p>
      )}
    </li>
  );
}

interface LibraryProps {
  skills: Skill[];
  flagged: Set<string>;
  held: Map<string, Lessons>;
  writes: boolean;
  results: Record<string, Written>;
  busy: Set<string>;
  onWrite: (name: string) => void;
}

function Library({ skills, flagged, held, writes, results, busy, onWrite }: LibraryProps) {
  if (skills.length === 0) return <p className="mt-4 text-sm text-neutral-400">No skills yet. Choose Add skills to add one.</p>;
  return (
    <ul aria-label="Library" className="mt-4">
      {skills.map((s) => (
        <LibraryRow key={s.id} skill={s} duplicate={flagged.has(s.id)} lessons={held.get(s.name) ?? noLessons} writes={writes} result={results[s.name]} busy={busy.has(s.name)} onWrite={() => onWrite(s.name)} />
      ))}
    </ul>
  );
}

interface RowProps {
  skill: Skill;
  duplicate: boolean;
  lessons: Lessons;
  writes: boolean;
  result: Written | undefined;
  busy: boolean;
  onWrite: () => void;
}

function LibraryRow({ skill, duplicate, lessons, writes, result, busy, onWrite }: RowProps) {
  const [confirming, setConfirming] = useState(false);
  const [open, setOpen] = useState(false);
  const { fresh, written } = lessons;
  const any = fresh.length + written.length > 0;
  const [copied, setCopied] = useState<"copied" | "selected" | null>(null);
  const command = useRef<HTMLElement>(null);
  const remove = useMutation({ mutationFn: () => removeSkill(skill.id), onSettled: () => setConfirming(false) });
  const text = `/foundry:${skill.name}`;
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      setCopied("copied");
    } catch {
      const range = document.createRange();
      if (command.current) range.selectNodeContents(command.current);
      window.getSelection()?.removeAllRanges();
      window.getSelection()?.addRange(range);
      setCopied("selected");
    }
  };
  return (
    <li aria-label={skill.name} data-skill={skill.id} className="border-b border-neutral-800 py-3.5">
      <div className="flex flex-wrap items-start gap-x-4 gap-y-2">
        <div className="min-w-0 flex-1 space-y-0.5">
          <p className="flex flex-wrap items-baseline gap-x-2 text-sm font-medium text-neutral-100">
            {skill.name}
            {duplicate && <span className="text-xs font-normal text-amber-300">Duplicate name</span>}
          </p>
          <p className="truncate text-xs text-neutral-400" title={skill.description.split("\n")[0]}>
            {skill.description.split("\n")[0]}
          </p>
          <p className="text-xs text-neutral-500">{sizeText(skill.size)}</p>
          {any && (
            <p className="flex flex-wrap gap-x-3 text-xs">
              {fresh.length > 0 && <span className="text-sky-300">{plural(fresh.length, "new lesson")}</span>}
              {written.length > 0 && <span className="text-neutral-400">{`${written.length} written, waiting for upload`}</span>}
            </p>
          )}
          <p className="flex items-center gap-2 text-xs">
            <code ref={command} className="font-mono text-neutral-300">
              {text}
            </code>
            <button type="button" onClick={() => void copy()} aria-label={`${copied === "copied" ? "Copied" : "Copy"} ${text}`} className={button}>
              {copied === "copied" ? "Copied" : "Copy"}
            </button>
          </p>
          {copied === "selected" && <p className="text-xs text-neutral-500">Selected: press Ctrl+C or ⌘C to copy it.</p>}
        </div>
        <div className="flex shrink-0 items-center gap-2">
          {fresh.length > 0 && (
            <button type="button" onClick={onWrite} disabled={busy} title={writes ? undefined : DOWNLOAD_TITLE} className={button}>
              {writes ? writeText(fresh.length) : `Download ${plural(fresh.length, "lesson")}`}
            </button>
          )}
          {any && (
            <button type="button" onClick={() => setOpen((now) => !now)} aria-expanded={open} aria-label={`${open ? "Hide" : "Show"} lessons for ${skill.name}`} className={button}>
              {open ? "Hide lessons" : "Lessons"}
            </button>
          )}
          {confirming ? (
            <>
              <button type="button" onClick={() => setConfirming(false)} disabled={remove.isPending} className={button}>
                Cancel
              </button>
              <button type="button" onClick={() => remove.mutate()} disabled={remove.isPending} className={dangerButton}>
                Remove skill
              </button>
            </>
          ) : (
            <button
              type="button"
              onClick={() => {
                remove.reset();
                setConfirming(true);
              }}
              aria-label={`Remove ${skill.name}`}
              className={button}
            >
              Remove
            </button>
          )}
        </div>
      </div>
      {remove.error && (
        <p role="alert" className="mt-1 text-xs text-red-400">
          {remove.error.message}
        </p>
      )}
      {result?.kind === "failed" && (
        <p role="alert" className="mt-1 text-xs text-red-400">
          {result.message}
        </p>
      )}
      {result && result.kind !== "failed" && (
        <p role="status" className="mt-1 text-xs text-emerald-300">
          {`${result.kind === "wrote" ? "Wrote" : "Downloaded"} ${plural(result.count, "lesson")} to ${result.file}`}
        </p>
      )}
      {open && any && (
        <div className="mt-2 space-y-2 border-l border-neutral-800 pl-3">
          {fresh.length > 0 && (
            <ul aria-label="New lessons" className="space-y-2">
              {fresh.map((l) => (
                <LessonItem key={l.id} lesson={l} />
              ))}
            </ul>
          )}
          {written.length > 0 && (
            <div>
              <p className="text-xs font-medium text-neutral-400">Written to folder</p>
              <ul aria-label="Written to folder" className="mt-1 space-y-2">
                {written.map((l) => (
                  <LessonItem key={l.id} lesson={l} />
                ))}
              </ul>
            </div>
          )}
        </div>
      )}
    </li>
  );
}

function LessonItem({ lesson }: { lesson: HeldLesson }) {
  const client = useQueryClient();
  const [whole, setWhole] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const discard = useMutation({ mutationFn: () => removeLesson(lesson.id), onSuccess: () => client.invalidateQueries({ queryKey: lessonsKey }), onSettled: () => setConfirming(false) });
  const lines = lesson.text.split("\n");
  const long = lines.length > LESSON_LINES;
  const date = new Date(lesson.at).toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });
  return (
    <li className="text-xs">
      <pre className="font-mono whitespace-pre-wrap text-neutral-200">{whole || !long ? lesson.text : lines.slice(0, LESSON_LINES).join("\n")}</pre>
      {long && (
        <button type="button" onClick={() => setWhole((now) => !now)} className="text-sky-300 hover:underline">
          {whole ? "Show less" : "Show all"}
        </button>
      )}
      <div className="mt-1 flex flex-wrap items-center gap-2 text-neutral-500">
        <span>{lesson.project_name ?? "no project"}</span>
        <span>·</span>
        <span>{date}</span>
        {confirming ? (
          <>
            <button type="button" onClick={() => setConfirming(false)} disabled={discard.isPending} className={button}>
              Cancel
            </button>
            <button type="button" onClick={() => discard.mutate()} disabled={discard.isPending} className={dangerButton}>
              Discard lesson
            </button>
          </>
        ) : (
          <button
            type="button"
            onClick={() => {
              discard.reset();
              setConfirming(true);
            }}
            className={button}
          >
            Discard
          </button>
        )}
      </div>
      {discard.error && (
        <p role="alert" className="mt-1 text-red-400">
          {discard.error.message}
        </p>
      )}
    </li>
  );
}
