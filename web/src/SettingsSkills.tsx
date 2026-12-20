import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { Skill, SharedSettings } from "./api";
import { sizeText } from "./Attachments";
import type { HeldLesson } from "./generated/rest";
import { plural } from "./labels";
import { canWrite, messageOf, useLessonWrites, writeText, type Written } from "./lessonWrite";
import { listLessons, removeLesson } from "./lessonsApi";
import { button, dangerButton, primaryButton } from "./Modal";
import { actingCoordinator, settingAccess } from "./settingAccess";
import { LockedReason } from "./SettingsFactory";
import { Page, pageAction, type PageProps } from "./SettingsRow";
import { finds, wordsOf } from "./findSkills";
import { FindSkill, Marked } from "./SkillFinder";
import { heldBySkill, type HeldBy } from "./settingsNav";
import { removeSkill, uploadSkill } from "./skillApi";
import * as handles from "./skillHandles";
import { newerStamp } from "./slashSkills";
import { bundle, canPick, choose, countText, inspect, pick, review, type Candidate, type Row } from "./skillPicker";

const NEEDS_CHROME = "Adding skills needs Chrome or Edge, with Foundry open at localhost or over HTTPS.";
const NO_SKILL = "That folder has no SKILL.md, and no folder in it has one.";
const DOWNLOAD_TITLE = "The next upload drops downloaded lessons, whether or not they were pasted.";
const LESSON_LINES = 3;

const lessonsKey = ["lessons"];

type Lessons = HeldBy<HeldLesson>;

const noLessons: Lessons = { fresh: [], written: [] };

const rank = (held: Lessons | undefined) => (held === undefined ? 2 : held.fresh.length > 0 ? 0 : held.written.length > 0 ? 1 : 2);

type Outcome = { kind: "imported"; name: string; replaced: boolean; kept: boolean } | { kind: "failed"; message: string };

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

function duplicates(skills: Skill[], stamps: Stamps): Set<string> {
  const stampOf = (s: Skill) => stamps[`skill:${s.id}`] ?? { seq: -1, by: "" };
  const flagged = new Set<string>();
  for (const s of skills) {
    if (skills.some((other) => other.id !== s.id && other.name === s.name && newerStamp(stampOf(other), stampOf(s)))) flagged.add(s.id);
  }
  return flagged;
}

export function SettingsSkills({ state, machines, here }: PageProps) {
  const acting = actingCoordinator(machines, here);
  const skillAccess = settingAccess("skill", acting, state.protocols, state.protocol);
  const lessonAccess = settingAccess("lesson", acting, state.protocols, state.protocol);
  const skillReason = skillAccess.editable ? undefined : skillAccess.reason;
  const lessonReason = lessonAccess.editable ? undefined : lessonAccess.reason;
  const skills = Object.values(state.settings.skills ?? {}).sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : a.id < b.id ? -1 : 1));
  const flagged = duplicates(skills, state.settings.stamps);
  const { reading, picked, none, problem } = useSyncExternalStore(subscribe, read);
  const supported = canPick();
  const writes = canWrite();
  const client = useQueryClient();
  const list = useQuery({ queryKey: [...lessonsKey, state.settings.seq], queryFn: listLessons, retry: false, placeholderData: (previous) => previous });
  const held = heldBySkill(list.data ?? [], new Set(skills.map((s) => s.name)));
  const rows = [...skills].sort((a, b) => rank(held.get(a.name)) - rank(held.get(b.name)));
  const freshSkills = [...new Set(rows.filter((s) => (held.get(s.name)?.fresh.length ?? 0) > 0).map((s) => s.name))];
  const freshCount = freshSkills.reduce((n, name) => n + held.get(name)!.fresh.length, 0);
  const { results, busy, writingAll, report, writeOne, writeAll } = useLessonWrites(
    freshSkills.map((name) => ({ name, lessons: held.get(name)!.fresh })),
    writes,
    () => client.invalidateQueries({ queryKey: lessonsKey }),
  );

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
    <Page
      title="Skills"
      intro="Skills you add here are kept for the whole fleet, each named by its slash command. Each new session starts with every skill kept here. Add one skill folder, or a library folder holding several."
      action={
        <button type="button" onClick={() => void add()} disabled={!supported || reading || picked !== null || !skillAccess.editable} className={pageAction}>
          Add skills
        </button>
      }
    >
      {!supported && <p className="mb-3 text-xs text-neutral-500">{NEEDS_CHROME}</p>}
      <LockedReason reason={skillReason} className="mb-3" />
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
            <button type="button" onClick={() => void writeAll()} disabled={writingAll || busy.size > 0 || !lessonAccess.editable} className={primaryButton}>
              Write all
            </button>
          )}
          <LockedReason reason={lessonReason} className="basis-full" />
        </section>
      )}
      {report && (
        <p role="status" className="mt-2 text-sm text-neutral-300">
          {report}
        </p>
      )}
      {picked && <Importing picked={picked} reason={skillReason} onClose={() => change((now) => ({ ...now, picked: null }))} />}
      <Library adding={picked !== null} skills={rows} flagged={flagged} held={held} writes={writes} results={results} busy={busy} skillReason={skillReason} lessonReason={lessonReason} onWrite={(name) => void writeOne(name)} />
    </Page>
  );
}

function Importing({ picked, reason, onClose }: { picked: Review; reason: string | undefined; onClose: () => void }) {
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
          <button type="button" onClick={() => void run()} disabled={running || importable.length === 0 || reason !== undefined} className={primaryButton}>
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
  adding: boolean;
  skills: Skill[];
  flagged: Set<string>;
  held: Map<string, Lessons>;
  writes: boolean;
  results: Record<string, Written>;
  busy: Set<string>;
  skillReason: string | undefined;
  lessonReason: string | undefined;
  onWrite: (name: string) => void;
}

function Library({ adding, skills, flagged, held, writes, results, busy, skillReason, lessonReason, onWrite }: LibraryProps) {
  const [query, setQuery] = useState("");
  if (skills.length === 0) return adding ? null : <p className="mt-4 text-sm text-neutral-400">No skills yet. Choose Add skills to add one.</p>;
  const words = wordsOf(query);
  const shown = skills.filter((s) => finds(s, words));
  return (
    <>
      <FindSkill query={query} onQuery={setQuery} shown={shown.length} total={skills.length} />
      <ul aria-label="Library" className="mt-1">
        {shown.map((s) => (
          <LibraryRow key={s.id} skill={s} words={words} duplicate={flagged.has(s.id)} lessons={held.get(s.name) ?? noLessons} writes={writes} result={results[s.name]} busy={busy.has(s.name)} skillReason={skillReason} lessonReason={lessonReason} onWrite={() => onWrite(s.name)} />
        ))}
      </ul>
    </>
  );
}

interface RowProps {
  skill: Skill;
  words: string[];
  duplicate: boolean;
  lessons: Lessons;
  writes: boolean;
  result: Written | undefined;
  busy: boolean;
  skillReason: string | undefined;
  lessonReason: string | undefined;
  onWrite: () => void;
}

function LibraryRow({ skill, words, duplicate, lessons, writes, result, busy, skillReason, lessonReason, onWrite }: RowProps) {
  const [confirming, setConfirming] = useState(false);
  const [open, setOpen] = useState(false);
  const { fresh, written } = lessons;
  const any = fresh.length + written.length > 0;
  const [copied, setCopied] = useState<"copied" | "selected" | null>(null);
  const command = useRef<HTMLElement>(null);
  useEffect(() => {
    if (copied !== "copied") return;
    const back = setTimeout(() => setCopied(null), 2000);
    return () => clearTimeout(back);
  }, [copied]);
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
        <div className="min-w-0 flex-[1_1_15rem] space-y-0.5">
          <p className="flex flex-wrap items-baseline gap-x-2 text-sm font-medium text-neutral-100">
            <span>
              <Marked text={skill.name} words={words} />
            </span>
            {duplicate && <span className="text-xs font-normal text-amber-300">Duplicate name</span>}
          </p>
          {words.length > 0 ? (
            <p className="text-xs whitespace-pre-line text-neutral-400">
              <Marked text={skill.description} words={words} />
            </p>
          ) : (
            <p className="truncate text-xs text-neutral-400" title={skill.description.split("\n")[0]}>
              {skill.description.split("\n")[0]}
            </p>
          )}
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
            <button type="button" onClick={onWrite} disabled={busy || lessonReason !== undefined} title={writes ? undefined : DOWNLOAD_TITLE} className={button}>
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
              <button type="button" onClick={() => remove.mutate()} disabled={remove.isPending || skillReason !== undefined} className={dangerButton}>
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
              disabled={skillReason !== undefined}
              aria-label={`Remove ${skill.name}`}
              className={button}
            >
              Remove
            </button>
          )}
        </div>
      </div>
      <LockedReason reason={skillReason} />
      {any && <LockedReason reason={lessonReason} />}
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
                <LessonItem key={l.id} lesson={l} reason={lessonReason} />
              ))}
            </ul>
          )}
          {written.length > 0 && (
            <div>
              <p className="text-xs font-medium text-neutral-400">Written to folder</p>
              <ul aria-label="Written to folder" className="mt-1 space-y-2">
                {written.map((l) => (
                  <LessonItem key={l.id} lesson={l} reason={lessonReason} />
                ))}
              </ul>
            </div>
          )}
        </div>
      )}
    </li>
  );
}

function LessonItem({ lesson, reason }: { lesson: HeldLesson; reason: string | undefined }) {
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
            <button type="button" onClick={() => discard.mutate()} disabled={discard.isPending || reason !== undefined} className={dangerButton}>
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
            disabled={reason !== undefined}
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
